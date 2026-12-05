use super::SceneGpu;
use crate::{
    dynamic::{
        DynamicBindings, DynamicError, DynamicGpu, OverlayImages, OverlayStaging, QuadTarget,
    },
    simulation::{UiOverlay, UiTarget},
};
use std::rc::Rc;
use std::sync::Arc;
use worldrunner_render_gpu::submission::{ConfigurationGuard, SubmissionAuthority, SubmitError};

#[derive(Debug)]
pub(crate) struct OverlayGpu {
    pub geometry: DynamicGpu,
    pub depth_test: bool,
    pub layout: wgpu::BindGroupLayout,
    pub stream_layout: Option<wgpu::BindGroupLayout>,
    source: Arc<UiOverlay>,
    targets: Vec<UiTarget>,
    layers: Option<wgpu::Texture>,
}

#[derive(Debug)]
pub enum OverlayInstallError<E> {
    Stage(DynamicError),
    BeforeCommit(E),
}
impl<E> From<DynamicError> for OverlayInstallError<E> {
    fn from(error: DynamicError) -> Self {
        Self::Stage(error)
    }
}

impl SceneGpu {
    /// Publishes the screen-space UI, reusing unchanged GPU resources. Rejected uploads preserve
    /// residency. A target without an offered texture draws as transparent black. The layer atlas
    /// stays the one [`Self::bind_ui_layers`] bound.
    pub fn set_ui_overlay(
        &mut self,
        device: &wgpu::Device,
        authority: &SubmissionAuthority,
        overlay: &Arc<UiOverlay>,
        targets: &[UiTarget],
    ) -> Result<(), DynamicError> {
        let layers = self.overlay.as_ref().and_then(|gpu| gpu.layers.clone());
        self.install_overlay::<std::convert::Infallible, _>(
            device,
            authority,
            overlay,
            targets,
            layers,
            None::<fn(&ConfigurationGuard) -> Result<(), std::convert::Infallible>>,
        )
        .map_err(stage_only)
    }

    pub fn set_ui_overlay_guarded<E>(
        &mut self,
        device: &wgpu::Device,
        authority: &SubmissionAuthority,
        overlay: &Arc<UiOverlay>,
        targets: &[UiTarget],
        before_commit: impl FnOnce(&ConfigurationGuard) -> Result<(), E>,
    ) -> Result<(), OverlayInstallError<E>> {
        let layers = self.overlay.as_ref().and_then(|gpu| gpu.layers.clone());
        self.install_overlay(
            device,
            authority,
            overlay,
            targets,
            layers,
            Some(before_commit),
        )
    }

    /// Binds the host's layer atlas, or leaves runs transparent with `None`. The overlay's
    /// owned textures stay resident.
    pub fn bind_ui_layers(
        &mut self,
        device: &wgpu::Device,
        authority: &SubmissionAuthority,
        layers: Option<&wgpu::Texture>,
    ) -> Result<(), DynamicError> {
        let Some(current) = &self.overlay else {
            return Ok(());
        };
        if current.layers.as_ref() == layers {
            return Ok(());
        }
        let (source, targets) = (current.source.clone(), current.targets.clone());
        self.install_overlay::<std::convert::Infallible, _>(
            device,
            authority,
            &source,
            &targets,
            layers.cloned(),
            None::<fn(&ConfigurationGuard) -> Result<(), std::convert::Infallible>>,
        )
        .map_err(stage_only)
    }

    fn install_overlay<E, F>(
        &mut self,
        device: &wgpu::Device,
        authority: &SubmissionAuthority,
        overlay: &Arc<UiOverlay>,
        targets: &[UiTarget],
        layers: Option<wgpu::Texture>,
        before_commit: Option<F>,
    ) -> Result<(), OverlayInstallError<E>>
    where
        F: FnOnce(&ConfigurationGuard) -> Result<(), E>,
    {
        let mut residency = self.overlay_lineage.borrow_mut();
        residency.check_owner(device, authority)?;
        let previous = self.overlay.as_deref();
        if previous.is_some_and(|gpu| {
            Arc::ptr_eq(&gpu.source, overlay) && gpu.targets == targets && gpu.layers == layers
        }) {
            if let Some(before_commit) = before_commit {
                let guard = replacement_guard(authority, true, true)?
                    .ok_or(DynamicError::StreamImagesBusy)?;
                before_commit(&guard).map_err(OverlayInstallError::BeforeCommit)?;
            }
            return Ok(());
        }
        let ordered = DynamicGpu::preflight_quads(
            device,
            &overlay.quads,
            overlay.textures.len() + overlay.targets.len(),
            overlay.streams.len(),
        )?;
        let plan = DynamicGpu::plan_overlay_images(
            device,
            OverlayImages {
                overlay,
                targets,
                atlas: layers.as_ref(),
                previous: previous.map(|gpu| (gpu.source.as_ref(), &gpu.geometry)),
            },
            &residency,
        )?;
        let exclusive = self
            .overlay
            .as_ref()
            .filter(|gpu| Rc::strong_count(gpu) == 1);
        // Scene replacements can share buffers even when their OverlayGpu objects differ.
        let stream_geometry = !overlay.streams.is_empty() || residency.has_slots();
        let may_write_geometry =
            !stream_geometry && exclusive.is_some() && Rc::strong_count(&self.overlay_lineage) == 1;
        let guard = replacement_guard(
            authority,
            plan.writes_planes,
            may_write_geometry || stream_geometry,
        )?;
        if let Some(before_commit) = before_commit {
            let guard = guard.as_ref().ok_or(DynamicError::StreamImagesBusy)?;
            before_commit(guard).map_err(OverlayInstallError::BeforeCommit)?;
        }
        let layout = previous.map_or_else(
            || crate::upload::material_bind_group_layout(device),
            |gpu| gpu.layout.clone(),
        );
        let mut geometry = DynamicGpu::default();
        geometry.stage_overlay_images(
            device,
            authority.queue(),
            plan,
            &mut residency,
            exclusive.map(|gpu| &gpu.geometry),
        )?;
        geometry.stage_quads(
            device,
            authority.queue(),
            DynamicBindings {
                placeholder: &self.retained.placeholder,
                sampler: &self.retained.sampler,
                target: QuadTarget::Overlay(OverlayStaging {
                    layout: &layout,
                    previous: previous.map(|gpu| &gpu.geometry),
                    write_in_place: may_write_geometry && guard.is_some(),
                }),
            },
            &ordered,
        )?;
        let stream_layout = if overlay.streams.is_empty() {
            None
        } else {
            Some(residency.layout().expect("staged stream layout").clone())
        };
        self.overlay = Some(Rc::new(OverlayGpu {
            geometry,
            layout,
            stream_layout,
            depth_test: overlay.needs_depth(),
            source: overlay.clone(),
            targets: targets.to_vec(),
            layers,
        }));
        if guard.is_some() {
            residency.collect(authority);
        }
        Ok(())
    }

    /// Retires unused stream plane sets after the submissions that can reference them settle.
    /// No work is blocked if a frame is being prepared or a capture still holds the authority.
    pub fn collect_ui_streams(&mut self, authority: &SubmissionAuthority) {
        let mut residency = self.overlay_lineage.borrow_mut();
        if residency.has_slots()
            && let Ok(_guard) = authority.try_replacement()
        {
            residency.collect(authority);
        }
    }
}

pub(super) fn lineage(
    device: &wgpu::Device,
    authority: &SubmissionAuthority,
    previous: Option<&SceneGpu>,
) -> Rc<std::cell::RefCell<crate::dynamic::StreamResidency>> {
    previous.map_or_else(
        || {
            Rc::new(std::cell::RefCell::new(
                crate::dynamic::StreamResidency::new(device, authority),
            ))
        },
        |gpu| gpu.overlay_lineage.clone(),
    )
}

fn replacement_guard(
    authority: &SubmissionAuthority,
    writes_planes: bool,
    useful: bool,
) -> Result<Option<ConfigurationGuard>, DynamicError> {
    if !useful {
        return Ok(None);
    }
    match authority.try_replacement() {
        Ok(guard) => Ok(Some(guard)),
        Err(SubmitError::Busy) if writes_planes => Err(DynamicError::StreamImagesBusy),
        Err(SubmitError::Busy) => Ok(None),
        Err(error) => Err(error.into()),
    }
}

#[cfg(all(test, feature = "test-support"))]
#[path = "overlay_tests.rs"]
mod tests;

#[cfg(all(test, feature = "test-support"))]
#[path = "overlay_stream_tests.rs"]
mod stream_tests;

fn stage_only(error: OverlayInstallError<std::convert::Infallible>) -> DynamicError {
    match error {
        OverlayInstallError::Stage(error) => error,
        OverlayInstallError::BeforeCommit(never) => match never {},
    }
}
