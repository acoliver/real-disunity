use super::{GpuContext, Presentation, Resident};
use crate::ViewerError;
use worldrunner_render_plan::SceneEffects;
use worldrunner_render_scene::compositor::{EnvironmentBindings, RendererConfiguration};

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

pub(super) fn register_declared(
    context: &GpuContext,
    resident: &mut Resident,
    game: &crate::GameRendering,
) -> Result<(), ViewerError> {
    let Some(register) = &game.declared else {
        return Ok(());
    };
    let resources = worldrunner_render_scene::compositor::GameResources::for_context(context);
    let (programs, route) =
        register(context, &resources).map_err(ViewerError::DeclaredRegistration)?;
    resident
        .scene_mut()
        .set_game_material_programs(&programs)
        .map_err(|error| ViewerError::DeclaredRegistration(error.to_string()))?;
    resident.scene_mut().set_declared_resources(resources);
    resident.scene_mut().set_deferred_route(route);
    Ok(())
}

pub(super) fn new_resident(
    context: &GpuContext,
    scene: &worldrunner_render_plan::RenderScene,
    shadows: Option<worldrunner_render_scene::shadows::DirectionalShadowSettings>,
    profile: crate::FrameProfile,
    presentation: &mut Presentation,
    tiers: &mut super::texture_tiers::TextureTiers,
    game: &crate::GameRendering,
) -> Result<Resident, ViewerError> {
    let mut prepared = worldrunner_render_scene::draw::PreparedScene::new(scene)?;
    let chosen = tiers.apply(context, &mut prepared, shadows, 0);
    let reservation = presentation.prepare_scene(context, &prepared, None)?;
    let mut resident = Resident::from_prepared(context, prepared, shadows, profile, None)?;
    resident
        .scene_mut()
        .retain_resource_reservation(reservation.resident);
    register_declared(context, &mut resident, game)?;
    install(context, &mut resident, presentation, scene.effects())?;
    drop(reservation.transient);
    tiers.chosen = chosen;
    Ok(resident)
}
