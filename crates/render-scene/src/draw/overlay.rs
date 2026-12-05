use super::SceneGpu;
use crate::{
    dynamic::{
        DynamicBindings, DynamicError, DynamicGpu, OverlayImages, OverlayStaging, QuadTarget,
    },
    simulation::{UiOverlay, UiTarget},
};
use std::rc::Rc;
use std::sync::Arc;
use worldrunner_render_gpu::submission::SubmissionAuthority;

#[derive(Debug)]
pub(crate) struct OverlayGpu {
    pub geometry: DynamicGpu,
    pub depth_test: bool,
    pub layout: wgpu::BindGroupLayout,
    source: Arc<UiOverlay>,
    targets: Vec<UiTarget>,
    layers: Option<wgpu::Texture>,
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
        self.install_overlay(device, authority, overlay, targets, layers)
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
        self.install_overlay(device, authority, &source, &targets, layers.cloned())
    }

    fn install_overlay(
        &mut self,
        device: &wgpu::Device,
        authority: &SubmissionAuthority,
        overlay: &Arc<UiOverlay>,
        targets: &[UiTarget],
        layers: Option<wgpu::Texture>,
    ) -> Result<(), DynamicError> {
        if let Some(index) = overlay
            .quads
            .iter()
            .position(|quad| quad.stream_slot.is_some())
        {
            return Err(DynamicError::InvalidQuad {
                index,
                field: "stream GPU staging is not implemented",
            });
        }
        let previous = self.overlay.as_deref();
        if previous.is_some_and(|gpu| {
            Arc::ptr_eq(&gpu.source, overlay) && gpu.targets == targets && gpu.layers == layers
        }) {
            return Ok(());
        }
        let layout = previous.map_or_else(
            || crate::upload::material_bind_group_layout(device),
            |gpu| gpu.layout.clone(),
        );
        let mut geometry = DynamicGpu::default();
        geometry.stage_overlay_images(
            device,
            authority.queue(),
            OverlayImages {
                overlay,
                targets,
                atlas: layers.as_ref(),
                previous: previous.map(|gpu| (gpu.source.as_ref(), &gpu.geometry)),
            },
        )?;
        // Submitted work sees old bytes by queue order. Recorded work, and another live scene
        // sharing this lineage, must keep their buffers if the bytes change.
        let guard = (previous.is_some() && Rc::strong_count(&self.overlay_lineage) == 1)
            .then(|| authority.try_replacement().ok())
            .flatten();
        geometry.set_quads(
            device,
            authority.queue(),
            DynamicBindings {
                placeholder: &self.retained.placeholder,
                sampler: &self.retained.sampler,
                target: QuadTarget::Overlay(OverlayStaging {
                    layout: &layout,
                    previous: previous.map(|gpu| &gpu.geometry),
                    write_in_place: guard.is_some(),
                }),
            },
            &overlay.quads,
        )?;
        self.overlay = Some(Rc::new(OverlayGpu {
            geometry,
            layout,
            depth_test: overlay.needs_depth(),
            source: overlay.clone(),
            targets: targets.to_vec(),
            layers,
        }));
        Ok(())
    }
}

#[cfg(all(test, feature = "test-support"))]
#[path = "overlay_tests.rs"]
mod tests;
