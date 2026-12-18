use super::readiness::{Dependencies, QueuedUpdate, SceneReadiness};
use super::{CameraContinuity, ObjectId, RenderScene, RetainedEvent, RetainedHost};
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
    pub(crate) fn take_replacement_event(&mut self) -> Option<RetainedEvent> {
        self.readiness.replacement_events.pop_front()
    }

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

    /// Commits CPU state after the renderer has exchanged its resident and frame configuration.
    pub(super) fn install_replacement(
        &mut self,
        replacement: Replacement,
        scene: Arc<RenderScene>,
    ) {
        let Replacement {
            camera,
            game,
            frame,
            capture_pool,
        } = replacement;
        self.options.pose = camera.pose;
        self.options.camera = camera.lens;
        self.options.camera_convention = camera.convention;
        self.options.game = game;
        self.options.frame_profile = frame.frame_profile;
        self.options.shadows = frame.shadows;
        self.options.presentation_budget = frame.presentation_budget;
        self.render.capture_pool = capture_pool;
        self.captures.geometry_ready = false;
        self.initial_scene = None;
        self.scene = Some((*scene).clone());
        self.derive_maps(scene);
        self.objects_stale = false;
        self.render.game_screen = None;
        self.render.world_procedural = None;
        self.readiness.camera = (camera.pose, camera.lens, camera.convention);
        self.readiness.world_view = None;
        self.readiness.shadow_policy = None;
        self.readiness.camera_history.publish(CameraContinuity::Cut);
        self.readiness.rebase_ui();
        self.scene_replacement_event(self.readiness.published, SceneReplacementOutcome::Published);
    }

    pub(crate) fn reject_replacement(&mut self, reason: String) {
        let front = self.readiness.queue.pop_front().expect("front replacement");
        assert!(matches!(front.update, QueuedUpdate::ReplaceScene(_)));
        self.readiness.rebase_ui();
        self.scene_replacement_event(
            front.generation,
            SceneReplacementOutcome::Rejected { reason },
        );
    }

    pub(super) fn cancel_preparations(&mut self) {
        if let Some(generation) = self.readiness.pending_replacement() {
            self.scene_replacement_event(generation, SceneReplacementOutcome::Cancelled);
        }
        self.readiness.queue.clear();
    }

    fn scene_replacement_event(&mut self, generation: u64, outcome: SceneReplacementOutcome) {
        self.readiness
            .replacement_events
            .push_back(RetainedEvent::SceneReplacement {
                generation,
                outcome,
            });
    }
}
