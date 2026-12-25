use super::{AllocationScope, PreparedResident, Presentation, QueuedUpdate, Resident, Streaming};
use crate::presentation::{Extents, PresentationPlan, PresentationPolicy, receiver_reservation};
use crate::renderer::{GpuContext, environment, shared::validate_scene_device};
use crate::{CapturePoolPolicy, RenderHost, ViewerError};
use worldrunner_render_scene::{Viewport, compositor::SceneFrameConfiguration};

impl Streaming {
    pub(super) fn publish_replacement(
        &mut self,
        context: &GpuContext,
        resident: &mut Resident,
        presentation: &mut Presentation,
        host: &mut RenderHost,
        viewport: Viewport,
    ) -> Result<(), ViewerError> {
        if let Err(error) = self.try_replacement(context, resident, presentation, host, viewport) {
            self.retire_candidate(context.submission().submitted_serial());
            context
                .submission()
                .check_device()
                .map_err(|loss| ViewerError::Gpu(loss.to_string()))?;
            host.reject_replacement(error.to_string());
        }
        Ok(())
    }

    fn try_replacement(
        &mut self,
        context: &GpuContext,
        resident: &mut Resident,
        presentation: &mut Presentation,
        host: &mut RenderHost,
        viewport: Viewport,
    ) -> Result<(), ViewerError> {
        let front = host.readiness.queue.front().expect("front replacement");
        let QueuedUpdate::ReplaceScene(candidate) = &front.update else {
            unreachable!("front scene replacement")
        };
        let scene = front
            .pick_scene
            .as_ref()
            .expect("replacement scene snapshot");
        validate_scene_device(context, scene, candidate.frame.shadows)?;
        let extents = Extents::for_device([viewport.width, viewport.height], context.device())?
            .expect("active viewport is nonzero");
        let overlay = host.readiness.overlay.as_ref();
        let policy = PresentationPolicy {
            receiver_gradients: receiver_reservation(candidate.frame.shadows),
            budget: candidate.frame.presentation_budget,
            capture_pool: CapturePoolPolicy::Fixed(candidate.capture_pool),
            recipes: true,
            game: candidate.game.clone(),
        };
        if self
            .replacement_registration
            .as_ref()
            .is_none_or(|(generation, _, _)| {
                !super::registration_matches(*generation, Some(front.generation))
            })
        {
            let (declared, route) = environment::Declared::register(context, &candidate.game)?;
            self.replacement_registration = Some((front.generation, declared, route));
        }
        let route = self
            .replacement_registration
            .as_ref()
            .and_then(|(_, _, route)| route.clone());
        let plan = PresentationPlan::new(
            context,
            presentation.output_format(),
            [extents.render, extents.surface],
            candidate.frame.frame_profile,
            scene.effects(),
            (&policy, route.as_ref()),
            overlay.is_some_and(|overlay| overlay.needs_depth()),
        )?;
        plan.settings.validate(context, route.as_ref())?;
        let beside = replacement_beside(&plan.settings, route.as_ref(), &context.device().limits());
        if !self.advance_preparation(context, None, (presentation, beside), front)?
            || host.publication_blocked()
        {
            return Ok(());
        }
        let pending = self.preparing.as_mut().expect("prepared scene replacement");
        let route = pending.resident.scene_mut().route_handle();
        let bindings = stage_scene(context, pending, host, &plan)?;
        let handles = front
            .ids
            .iter()
            .copied()
            .zip(pending.resident.scene_mut().instance_handles())
            .collect();
        if host.publication_blocked() {
            return Ok(());
        }
        presentation.replace_scene(
            context,
            plan,
            SceneFrameConfiguration {
                budget: policy.budget.allocation_policy(),
                environment: bindings,
                route,
            },
        )?;
        let pending = self.preparing.take().expect("staged scene");
        let serial = context.submission().submitted_serial();
        let mut old = std::mem::replace(resident, pending.resident);
        self.carried.add(&old.scene_mut().take_statistics());
        self.retired.push_back((serial, old));
        self.retired_reservations
            .push_back((serial, vec![std::sync::Arc::new(pending.transient)]));
        self.objects.handles = Some(handles);
        self.shadows = candidate.frame.shadows;
        self.profile = candidate.frame.frame_profile;
        self.shadow_policy = None;
        self.tiers.chosen = pending.chosen;
        self.replacement_registration = None;
        host.publish_front();
        Ok(())
    }
}

fn stage_scene(
    context: &GpuContext,
    pending: &mut PreparedResident,
    host: &RenderHost,
    plan: &PresentationPlan,
) -> Result<Option<worldrunner_render_scene::compositor::EnvironmentBindings>, ViewerError> {
    let scope = AllocationScope::new(context.device());
    let result = (|| {
        let gpu = pending.resident.scene_mut();
        gpu.finish_retained_terrain();
        if let Some(overlay) = &host.readiness.overlay {
            gpu.set_ui_overlay(
                context.device(),
                context.submission(),
                overlay,
                &host.ui_targets,
            )?;
            gpu.bind_ui_layers(
                context.device(),
                context.submission(),
                host.ui_layers.as_ref(),
            )?;
        }
        environment::bindings(
            &mut pending.resident,
            &plan.settings,
            pending.scene.effects(),
        )
    })();
    scope
        .finish()
        .map_err(worldrunner_render_post::PostError::from)?;
    result
}

/// What a scene replacement allocates beside its scene: the renderer generation built while the
/// live one still holds its storage, game targets included (a new scene keeps none of the live
/// store). A plan past the device limits fills it.
fn replacement_beside(
    settings: &worldrunner_render_scene::compositor::RendererConfiguration,
    route: Option<&worldrunner_render_scene::compositor::RouteHandle>,
    limits: &wgpu::Limits,
) -> u64 {
    match settings.allocations_with_route(route) {
        Ok(allocations) => allocations.validate(limits).unwrap_or(u64::MAX),
        Err(_) => u64::MAX,
    }
}

#[cfg(test)]
#[path = "replacement_tests.rs"]
mod tests;
