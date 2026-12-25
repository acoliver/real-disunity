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
        let (front, candidate, scene) = match host.readiness.queue.front() {
            Some(front) => match (&front.update, front.pick_scene.as_ref()) {
                (QueuedUpdate::ReplaceScene(candidate), Some(scene)) => (front, candidate, scene),
                (QueuedUpdate::ReplaceScene(_), None) => {
                    return Err(ViewerError::Driver(
                        "replacement scene snapshot missing".into(),
                    ));
                }
                _ => {
                    return Err(ViewerError::Driver(
                        "front update is not a scene replacement".into(),
                    ));
                }
            },
            None => return Err(ViewerError::Driver("front replacement missing".into())),
        };
        validate_scene_device(context, scene, candidate.frame.shadows)?;
        let policy = replacement_policy(&candidate.frame, candidate.capture_pool, &candidate.game);
        let look = (candidate.frame.frame_profile, &policy);
        let plan = replacement_plan(context, presentation, host, look, scene, viewport)?;
        let beside = replacement_beside(&plan.settings, &context.device().limits());
        if !self.advance_preparation(context, None, (presentation, beside), front)?
            || host.publication_blocked()
        {
            return Ok(());
        }
        let Some(pending) = self.preparing.as_mut() else {
            return Err(ViewerError::Driver(
                "prepared scene replacement missing".into(),
            ));
        };
        // The prepared scene holds the route whose depth the game may declare.
        let route = pending.resident.scene_mut().route_handle();
        plan.settings.validate(context, route.as_ref())?;
        let bindings = stage_scene(context, pending, host, &plan)?;
        let handles = replacement_handles(front, pending);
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
        let Some(pending) = self.preparing.take() else {
            return Err(ViewerError::Driver("staged scene missing".into()));
        };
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
        host.publish_front();
        Ok(())
    }
}

fn replacement_handles(
    front: &crate::retained::readiness::Preparation,
    pending: &mut PreparedResident,
) -> std::collections::BTreeMap<crate::ObjectId, worldrunner_render_scene::draw::InstanceHandle> {
    front
        .ids
        .iter()
        .copied()
        .zip(pending.resident.scene_mut().instance_handles())
        .collect()
}

fn replacement_policy(
    frame: &crate::FrameSettings,
    capture_pool: u64,
    game: &crate::GameRendering,
) -> PresentationPolicy {
    PresentationPolicy {
        receiver_gradients: receiver_reservation(frame.shadows),
        budget: frame.presentation_budget,
        capture_pool: CapturePoolPolicy::Fixed(capture_pool),
        recipes: true,
        game: game.clone(),
    }
}

fn replacement_plan(
    context: &GpuContext,
    presentation: &Presentation,
    host: &RenderHost,
    (profile, policy): (crate::FrameProfile, &PresentationPolicy),
    scene: &worldrunner_render_plan::RenderScene,
    viewport: Viewport,
) -> Result<PresentationPlan, ViewerError> {
    let Some(extents) = Extents::for_device([viewport.width, viewport.height], context.device())?
    else {
        return Err(ViewerError::InvalidOptions(
            "replacement viewport must be nonzero",
        ));
    };
    let overlay = host.readiness.overlay.as_ref();
    PresentationPlan::new(
        context,
        presentation.output_format(),
        [extents.render, extents.surface],
        profile,
        scene.effects(),
        policy,
        overlay.is_some_and(|overlay| overlay.needs_depth()),
    )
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
    limits: &wgpu::Limits,
) -> u64 {
    settings.allocations().validate(limits).unwrap_or(u64::MAX)
}

#[cfg(test)]
#[path = "replacement_tests.rs"]
mod tests;
