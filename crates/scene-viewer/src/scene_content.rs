use crate::{OrbitCamera, PresentationCadence, SceneContent, ViewerError, ViewerOptions};
use worldrunner_render_plan::{RenderScene, SceneAlphaMode, SceneEffects, SceneObject};
use worldrunner_render_post::FrameError;

#[cfg(test)]
mod tests;

pub(crate) struct ValidatedScene {
    pub options: ViewerOptions,
    /// Present only when normalization changes the authored scene.
    pub scene_override: Option<RenderScene>,
    pub capture_pool: u64,
}

pub(crate) fn validate_scene_content(
    mut options: ViewerOptions,
    content: &SceneContent,
) -> Result<ValidatedScene, ViewerError> {
    options.pose = content.camera.pose;
    options.camera = content.camera.lens;
    options.camera_convention = content.camera.convention;
    options.game = content.game.clone();
    if let Some(settings) = content.settings {
        options.frame_profile = settings.frame_profile;
        options.presentation_budget = settings.presentation_budget;
        options.shadows = settings.shadows;
    }
    let scene_override = match options.ssr {
        Some(ssr) if content.scene.effects().and_then(|effects| effects.ssr()) != Some(&ssr) => {
            let Some(effects) = content.scene.effects() else {
                ssr.validate()
                    .map_err(|error| ViewerError::Driver(error.to_string()))?;
                return Err(ViewerError::InvalidOptions(
                    "SSR override requires authored scene effects",
                ));
            };
            let effects = effects
                .clone()
                .with_ssr(ssr)
                .map_err(|error| ViewerError::Driver(error.to_string()))?;
            Some(
                content
                    .scene
                    .with_objects_and_effects(
                        content.scene.geometry().objects().to_vec(),
                        Some(effects),
                    )
                    .map_err(|error| ViewerError::Driver(error.to_string()))?,
            )
        }
        _ => None,
    };
    let scene = scene_override.as_ref().unwrap_or(&content.scene);
    validate(scene, &options)?;
    worldrunner_render_scene::draw::validate_decal_materials(scene)?;
    let capture_pool = options.capture_pool.effective_bytes(
        options.frame_profile.target().1,
        crate::retained::ao_format(scene.effects()),
    )?;
    Ok(ValidatedScene {
        options,
        scene_override,
        capture_pool,
    })
}

pub(crate) fn validate(scene: &RenderScene, options: &ViewerOptions) -> Result<(), ViewerError> {
    validate_presentation(options)?;
    validate_scene_mesh_alpha(scene)?;
    if options.activity_reason.as_ref().is_empty() {
        return Err(ViewerError::InvalidOptions(
            "activity reason must be nonempty",
        ));
    }
    if let PresentationCadence::Fixed(interval) = options.cadence
        && (interval.is_zero() || std::time::Instant::now().checked_add(interval).is_none())
    {
        return Err(ViewerError::InvalidOptions(
            "frame interval must be positive and representable",
        ));
    }
    if !(1..=3).contains(&options.frames_in_flight) {
        return Err(ViewerError::InvalidOptions(
            "frames in flight must be in 1..=3",
        ));
    }
    if options.size.iter().any(|&side| side == 0 || side > 4096) {
        return Err(ViewerError::InvalidOptions(
            "window dimensions must be in 1..=4096",
        ));
    }

    if let Some(ssr) = scene.effects().and_then(|effects| effects.ssr()) {
        ssr.validate()
            .map_err(|error| ViewerError::Driver(error.to_string()))?;
    }
    if let Some(water) = scene.effects().and_then(|effects| effects.water()) {
        worldrunner_render_scene::water::validate_settings(water)?;
    }
    OrbitCamera::new(options.pose, options.orbit)?;
    worldrunner_render_scene::SceneView::with_convention(
        options.pose,
        options.camera,
        worldrunner_render_scene::Viewport {
            width: options.size[0],
            height: options.size[1],
        },
        options.camera_convention,
    )?;
    Ok(())
}

fn validate_presentation(options: &ViewerOptions) -> Result<(), ViewerError> {
    options.presentation_budget.validate()?;
    options.capture_pool.validate()?;
    if options.desired_maximum_frame_latency == 0 {
        return Err(ViewerError::InvalidOptions(
            "desired maximum frame latency must be positive",
        ));
    }
    Ok(())
}

pub(crate) fn validate_scene_mesh_alpha(scene: &RenderScene) -> Result<(), FrameError> {
    validate_mesh_alpha(
        scene,
        scene.effects(),
        scene.geometry().objects().iter().copied(),
    )
}

pub(crate) fn validate_mesh_alpha(
    scene: &RenderScene,
    effects: Option<&SceneEffects>,
    objects: impl IntoIterator<Item = SceneObject>,
) -> Result<(), FrameError> {
    if effects.is_some_and(SceneEffects::mesh_alpha) {
        return Ok(());
    }
    let uses_blend = |object: SceneObject| {
        let blends = |material: worldrunner_render_plan::MaterialHandle| {
            matches!(
                scene.resources().materials()[material.raw() as usize].alpha_mode(),
                SceneAlphaMode::Blend(_)
            )
        };
        scene.geometry().meshes()[object.mesh().raw() as usize]
            .lods()
            .iter()
            .any(|lod| {
                lod.material_slots().map_or_else(
                    || blends(object.material()),
                    |slots| slots.iter().any(|slot| blends(slot.material())),
                )
            })
    };
    if objects.into_iter().any(uses_blend) {
        return Err(FrameError::MeshAlphaNotConfigured);
    }
    Ok(())
}
