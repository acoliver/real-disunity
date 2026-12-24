use super::{GpuContext, Presentation, Resident};
use crate::ViewerError;
use worldrunner_render_plan::SceneEffects;
use worldrunner_render_scene::compositor::{
    EnvironmentBindings, RendererConfiguration, RouteHandle,
};

pub(super) fn install(
    context: &GpuContext,
    resident: &mut Resident,
    presentation: &mut Presentation,
    effects: Option<&SceneEffects>,
) -> Result<(), ViewerError> {
    if let Some(bindings) = bindings(resident, presentation.scheduler.configuration(), effects)? {
        presentation.scheduler.set_scene_environment(
            context.device(),
            &bindings.maps,
            bindings.consumers,
        )?;
    }
    Ok(())
}

pub(super) fn bindings(
    resident: &mut Resident,
    settings: &RendererConfiguration,
    effects: Option<&SceneEffects>,
) -> Result<Option<EnvironmentBindings>, ViewerError> {
    let Some(environment) = effects.and_then(SceneEffects::environment) else {
        return Ok(None);
    };
    if environment.consumers.water() && settings.water.is_empty()
        || environment.consumers.reflections() && !settings.ssr.is_some_and(|s| s.enabled)
    {
        return Err(ViewerError::UnsupportedScene(
            "environment consumer is not enabled",
        ));
    }
    Ok(Some(EnvironmentBindings {
        maps: resident.scene_mut().environment_maps(environment)?,
        consumers: environment.consumers,
    }))
}

/// What a game's registration declared for one resident scene, before that scene exists.
pub(super) struct Declared {
    programs: worldrunner_render_scene::GameMaterialPrograms,
    resources: worldrunner_render_scene::compositor::GameResources,
    route: Option<(
        worldrunner_render_scene::draw::DeferredRoute,
        worldrunner_render_scene::draw::DeferredSlot,
    )>,
}

impl Declared {
    /// Runs the game's registration, if it has one. The handle lends the route's targets to the
    /// renderer generation that will draw the scene, which must be built with it.
    pub(super) fn register(
        context: &GpuContext,
        game: &crate::GameRendering,
    ) -> Result<(Option<Self>, Option<RouteHandle>), ViewerError> {
        let Some(register) = &game.declared else {
            return Ok((None, None));
        };
        let resources = worldrunner_render_scene::compositor::GameResources::for_context(context);
        let registered = register
            .register(context, &resources)
            .map_err(ViewerError::DeclaredRegistration)?;
        let programs = registered.programs;
        let route = registered.route;
        let (route, handle) = route
            .map(|route| {
                let (slot, handle) = route.shared_slot();
                ((route, slot), handle)
            })
            .unzip();
        let declared = Self {
            programs,
            resources,
            route,
        };
        Ok((Some(declared), handle))
    }

    fn install(self, resident: &mut Resident) -> Result<(), ViewerError> {
        let scene = resident.scene_mut();
        scene
            .set_game_material_programs(&self.programs)
            .map_err(|error| ViewerError::DeclaredRegistration(error.to_string()))?;
        scene.set_declared_resources(self.resources);
        let (route, slot) = self.route.unzip();
        scene.set_deferred_route_with_slot(route, slot);
        Ok(())
    }
}

pub(super) fn register_declared(
    context: &GpuContext,
    resident: &mut Resident,
    game: &crate::GameRendering,
) -> Result<(), ViewerError> {
    match Declared::register(context, game)?.0 {
        Some(declared) => declared.install(resident),
        None => Ok(()),
    }
}

pub(super) fn new_resident(
    context: &GpuContext,
    scene: &worldrunner_render_plan::RenderScene,
    shadows: Option<worldrunner_render_scene::shadows::DirectionalShadowSettings>,
    profile: crate::FrameProfile,
    presentation: &mut Presentation,
    tiers: &mut super::texture_tiers::TextureTiers,
    declared: Option<Declared>,
) -> Result<Resident, ViewerError> {
    let mut prepared = worldrunner_render_scene::draw::PreparedScene::new(scene)?;
    let chosen = tiers.apply(context, &mut prepared, shadows, 0);
    let reservation = presentation.prepare_scene(context, &prepared, None)?;
    let mut resident = Resident::from_prepared(context, prepared, shadows, profile, None)?;
    resident
        .scene_mut()
        .retain_resource_reservation(reservation.resident);
    if let Some(declared) = declared {
        declared.install(&mut resident)?;
    }
    install(context, &mut resident, presentation, scene.effects())?;
    drop(reservation.transient);
    tiers.chosen = chosen;
    Ok(resident)
}
