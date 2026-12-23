use super::readiness::{Dependencies, QueuedUpdate, SceneReadiness};
use super::{ObjectId, RenderScene, RetainedHost};
use crate::{
    FrameSettings, GameRendering, SceneContent, SceneStartCamera, ViewerError,
    scene_content::validate_scene_content,
};
use std::sync::Arc;
use worldrunner_render_plan::SceneTerrain;

/// Terminal result of an accepted whole-scene update.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SceneReplacementOutcome {
    /// The host and renderer switched together. GPU completion is independent.
    Published,
    /// Preparation or admission refused the candidate. The previous scene stays installed.
    Rejected { reason: String },
    /// The session ended before the replacement could publish.
    Cancelled,
}

#[derive(Debug)]
pub(crate) struct Replacement {
    pub camera: SceneStartCamera,
    pub game: GameRendering,
    pub frame: FrameSettings,
    pub capture_pool: u64,
}

impl RetainedHost {
    pub(super) fn enqueue_replacement(
        &mut self,
        content: SceneContent,
        dependencies: Dependencies,
    ) -> Result<(), ViewerError> {
        let candidate = validate_scene_content(self.options.clone(), &content)?;
        let scene = Arc::new(candidate.scene_override.unwrap_or(content.scene));
        let options = candidate.options;
        dependencies.validate_pages(scene.terrain(), &options)?;
        if dependencies.geometry
            && (options.game.passes.replaces_stock_terrain()
                || scene
                    .terrain()
                    .and_then(SceneTerrain::streaming_policy)
                    .is_none())
        {
            return Err(ViewerError::InvalidOptions(
                "geometry dependency requires stock terrain streaming",
            ));
        }
        let metadata = SceneReadiness::new(Some(&scene), &options);
        let ids = (0..scene.geometry().objects().len() as u64)
            .map(ObjectId)
            .collect();
        let decal_ids = (0..scene.decals().len() as u64).collect();
        self.enqueue_preparation(
            QueuedUpdate::ReplaceScene(Replacement {
                camera: content.camera,
                game: options.game,
                frame: FrameSettings {
                    frame_profile: options.frame_profile,
                    shadows: options.shadows,
                    presentation_budget: options.presentation_budget,
                },
                capture_pool: candidate.capture_pool,
            }),
            Some(scene),
            metadata,
            dependencies,
            ids,
            decal_ids,
        );
        Ok(())
    }

    /// Commits main's side of a whole-scene replacement after the renderer has exchanged its
    /// resident and frame configuration.
    pub(super) fn install_replacement(
        &mut self,
        replacement: Replacement,
        scene: Arc<RenderScene>,
    ) {
        let Replacement {
            camera,
            game,
            frame,
            capture_pool: _,
        } = replacement;
        self.options.pose = camera.pose;
        self.options.camera = camera.lens;
        self.options.camera_convention = camera.convention;
        self.options.game = game;
        self.options.frame_profile = frame.frame_profile;
        self.options.shadows = frame.shadows;
        self.options.presentation_budget = frame.presentation_budget;
        self.initial_scene = None;
        self.scene = Some((*scene).clone());
        self.derive_maps(scene);
        self.visible.clear();
        self.objects_stale = false;
    }

    /// Returns main to the scene before a refused settings edit.
    pub(super) fn restore_settings(
        &mut self,
        scene: Box<RenderScene>,
        decal_ids: Vec<u64>,
        camera: (
            worldrunner_render_scene::CameraPose,
            worldrunner_render_plan::SceneCamera,
            worldrunner_camera::ViewConvention,
        ),
    ) {
        self.decals = decal_ids
            .into_iter()
            .zip(scene.decals().iter().copied())
            .collect();
        self.scene = Some(*scene);
        self.objects.clone_from(self.picking.published_objects());
        self.visible.clone_from(self.picking.published_visibility());
        self.objects_stale = true;
        (
            self.options.pose,
            self.options.camera,
            self.options.camera_convention,
        ) = camera;
    }
}
