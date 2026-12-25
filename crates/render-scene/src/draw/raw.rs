//! Raw colour recording with encoder-bound last-visible history publication.
use worldrunner_render_gpu::submission::{Publications, RecordingRenderPass, capture::WriteError};

use super::{SceneGpu, ScenePipelines};

impl SceneGpu {
    /// Records raw colour and publishes last-colour transforms on successful enqueue.
    /// Selection and statistics remain unpublished. The pass must belong to a recording frame.
    ///
    /// # Errors
    /// Returns the capture write error before recording any scene draws, or why a scene draw
    /// could not record.
    ///
    /// # Panics
    /// Panics before drawing when instances need preparation, celestial meshes or physical
    /// skies require composition, or dynamic quads were prepared for another pass.
    pub fn draw(
        &self,
        pass: RecordingRenderPass<'_>,
        pipelines: &ScenePipelines,
    ) -> Result<(), worldrunner_render_post::FrameError> {
        Self::draw_many(pass, &[(self, pipelines)])
    }

    /// Records several scenes in one pass, validating every scene before the first draw.
    /// Each scene publishes only its immutable last-colour candidate on successful enqueue.
    pub fn draw_many(
        pass: RecordingRenderPass<'_>,
        scenes: &[(&Self, &ScenePipelines)],
    ) -> Result<(), worldrunner_render_post::FrameError> {
        let (mut pass, owner) = pass.into_recording_parts();
        for &(scene, pipelines) in scenes {
            scene.validate_raw(&owner, pipelines);
            owner
                .write(scene.instance_history_key())
                .map_err(capture_write_error)?;
        }
        for &(scene, pipelines) in scenes {
            let drawn = scene.draw_color(&mut pass, pipelines, None)?;
            if let Some(stats) = drawn.light_statistics {
                scene.record_drawn_light_statistics(stats);
            }
            scene
                .stage_instance_history(&owner)
                .map_err(capture_write_error)?;
        }
        Ok(())
    }

    fn validate_raw(&self, owner: &Publications, pipelines: &ScenePipelines) {
        assert!(
            self.celestial.is_none(),
            "celestial meshes require FrameEncoding::encode_scene"
        );
        assert!(
            !self
                .sky
                .as_ref()
                .is_some_and(crate::sky::Sky::requires_preparation),
            "physical skies require compositor preparation"
        );
        assert!(
            self.instances.ready_for(Some(owner)),
            "flush instance updates before drawing"
        );
        assert!(
            self.blend_depth_write().is_none(),
            "blended objects require FrameEncoding::encode_scene"
        );
        self.drawing_uniform();
        self.dynamic.validate_draw(pipelines);
    }
}

fn capture_write_error(error: WriteError) -> worldrunner_render_post::FrameError {
    worldrunner_render_post::FrameError::ResourceContract(
        worldrunner_render_post::contracts::ContractError::CaptureWrite(error),
    )
}
