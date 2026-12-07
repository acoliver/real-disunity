use super::{ConfiguredFrameRenderer, FrameRenderer, RendererConfiguration, snapshots};
use crate::device::GpuContext;
use crate::water::planning::BeforeAlphaDepth;
use worldrunner_render_gpu::configuration::{
    AllocationBudgetPolicy, AllocationReservation, Configuration, ConfigurationError,
};
use worldrunner_render_gpu::submission::SubmissionAuthority;
use worldrunner_render_post::PostError;

#[derive(Default)]
pub(super) struct Residency {
    pub(super) present: bool,
    retired: Vec<(SubmissionAuthority, u64, AllocationReservation)>,
}

impl Residency {
    pub(super) fn collect(&mut self) {
        self.retired
            .retain(|(authority, serial, _)| !authority.settled_through(*serial));
    }
}

pub(super) fn reserve_replacement(
    state: &mut Configuration<FrameRenderer>,
    context: &GpuContext,
    settings: &RendererConfiguration,
    present: bool,
    policy: Option<AllocationBudgetPolicy>,
) -> Result<Option<AllocationReservation>, ConfigurationError<PostError>> {
    snapshots::mesh_alpha_allocations(settings, present)
        .map(|set| state.reserve(&context.device().limits(), set, policy))
        .transpose()
}

impl ConfiguredFrameRenderer {
    /// Changes resident stock mesh alpha demand without rebuilding targets or effects.
    /// Call with `true` before publishing the first blended placement. Budget refusal leaves the
    /// current renderer unchanged. After removing the last placement, call with `false`.
    pub fn set_scene_mesh_alpha(
        &mut self,
        context: &GpuContext,
        present: bool,
    ) -> Result<(), ConfigurationError<PostError>> {
        if present == self.mesh_alpha.present {
            return Ok(());
        }
        if !self.state.uses_authority(context.submission()) {
            return Err(ConfigurationError::ForeignDevice);
        }
        if present {
            self.collect();
            let reservation =
                reserve_replacement(&mut self.state, context, &self.settings, true, None)?;
            self.state.current_mut().before_alpha_depth = BeforeAlphaDepth::Budgeted(reservation);
        } else if let BeforeAlphaDepth::Budgeted(Some(reservation)) = std::mem::replace(
            &mut self.state.current_mut().before_alpha_depth,
            BeforeAlphaDepth::Budgeted(None),
        ) {
            let renderer = self.state.current_mut();
            if let Some(banks) = &mut renderer.snapshots {
                for bank in banks {
                    bank.before_alpha = None;
                }
            }
            renderer.plan_cache.borrow_mut().evict_pre_alpha_snapshots();
            let authority = context.submission();
            self.mesh_alpha.retired.push((
                authority.clone(),
                authority.submitted_serial(),
                reservation,
            ));
            self.collect();
        }
        self.mesh_alpha.present = present;
        Ok(())
    }
}
