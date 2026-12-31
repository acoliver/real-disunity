use super::{AllocationScope, PreparedResident, Presentation, QueuedUpdate, Resident, Streaming};
use crate::presentation::{Extents, PresentationPlan, PresentationPolicy, receiver_reservation};
use crate::renderer::{GpuContext, environment, shared::validate_scene_device};
use crate::{CapturePoolPolicy, RenderHost, ViewerError};
use worldrunner_render_scene::{
    Viewport,
    compositor::{RouteHandle, SceneFrameConfiguration},
};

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
        let (front, candidate, scene) = front_replacement(host)?;
        validate_scene_device(context, scene, candidate.frame.shadows)?;
        let policy = replacement_policy(
            &candidate.frame,
            (presentation.cap_bytes, candidate.capture_pool),
            &candidate.game,
        );
        let (route, scene_instance) =
            self.replacement_route(context, front.generation, &candidate.game)?;
        let look = (candidate.frame.frame_profile, &policy, route.as_ref());
        let plan = replacement_plan(context, presentation, host, look, scene, viewport)?;
        let beside = replacement_beside(&plan.settings, route.as_ref(), &context.device().limits());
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
        let route = pending.resident.scene_mut().route_handle();
        let bindings = stage_scene(context, pending, host, &plan)?;
        let handles = replacement_handles(front, pending);
        if host.publication_blocked() {
            return Ok(());
        }
        presentation.replace_scene(
            context,
            plan,
            SceneFrameConfiguration {
                budget: worldrunner_render_gpu::configuration::AllocationBudgetPolicy::Fixed(
                    crate::presentation::cap_budget(presentation.cap_bytes),
                ),
                environment: bindings,
                route,
                scene: scene_instance,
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
        self.replacement_registration = None;
        host.publish_front();
        Ok(())
    }

    /// The route the front replacement's game registers. One registration serves every attempt at
    /// that replacement, so its plan can count the route's targets before the scene is prepared.
    fn replacement_route(
        &mut self,
        context: &GpuContext,
        front: u64,
        game: &crate::GameRendering,
    ) -> Result<
        (
            Option<RouteHandle>,
            Option<worldrunner_render_scene::compositor::GameSceneInstance>,
        ),
        ViewerError,
    > {
        if let Some(registration) = &self.replacement_registration
            && super::registration_matches(registration.generation, Some(front))
        {
            return Ok((registration.route.clone(), registration.scene.clone()));
        }
        let registered = environment::Declared::register(context, game)?;
        self.replacement_registration = Some(super::ReplacementRegistration {
            generation: front,
            declared: registered.declared,
            route: registered.route.clone(),
            scene: registered.scene.clone(),
        });
        Ok((registered.route, registered.scene))
    }
}

fn front_replacement(
    host: &RenderHost,
) -> Result<
    (
        &crate::retained::readiness::Preparation,
        &crate::retained::replacement::Replacement,
        &worldrunner_render_plan::RenderScene,
    ),
    ViewerError,
> {
    let Some(front) = host.readiness.queue.front() else {
        return Err(ViewerError::Driver("front replacement missing".into()));
    };
    let QueuedUpdate::ReplaceScene(candidate) = &front.update else {
        return Err(ViewerError::Driver(
            "front update is not a scene replacement".into(),
        ));
    };
    let Some(scene) = front.pick_scene.as_deref() else {
        return Err(ViewerError::Driver(
            "replacement scene snapshot missing".into(),
        ));
    };
    Ok((front, candidate, scene))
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
    (presentation_cap_bytes, capture_pool): (Option<u64>, u64),
    game: &crate::GameRendering,
) -> PresentationPolicy {
    PresentationPolicy {
        receiver_gradients: receiver_reservation(frame.shadows),
        presentation_cap_bytes,
        capture_pool: CapturePoolPolicy::Fixed(capture_pool),
        recipes: true,
        game: game.clone(),
    }
}

fn replacement_plan(
    context: &GpuContext,
    presentation: &Presentation,
    host: &RenderHost,
    (profile, policy, route): (
        crate::FrameProfile,
        &PresentationPolicy,
        Option<&RouteHandle>,
    ),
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
    let plan = PresentationPlan::new(
        context,
        presentation.output_format(),
        [extents.render, extents.surface],
        profile,
        scene.effects(),
        (policy, route),
        overlay.is_some_and(|overlay| overlay.needs_depth()),
    )?;
    plan.settings.validate(context, route)?;
    Ok(plan)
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
    route: Option<&RouteHandle>,
    limits: &wgpu::Limits,
) -> u64 {
    match settings.new_scene_allocations_with_route(route) {
        Ok(allocations) => allocations
            .validate(limits)
            .and_then(|_| allocations.gpu_bytes(limits))
            .unwrap_or(u64::MAX),
        Err(_) => u64::MAX,
    }
}

#[cfg(test)]
#[path = "replacement_tests.rs"]
mod tests;
