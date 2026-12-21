//! Contour scheduling and capture at the retained stock geometry boundary.
use super::FrameRenderer;
use super::pass_plan::PassPlanMut;
use worldrunner_render_post::{AttachmentView, FeatureDeclaration, FrameError, PassDeclaration};

/// The device that provisions contour resources and the encoder their passes are scheduled
/// against and their per-frame parameters are staged into.
pub(crate) struct ContourEncoding<'a> {
    pub device: &'a wgpu::Device,
    pub encoder: &'a mut wgpu::CommandEncoder,
}

/// The resident scene state and pipelines a frame's contour draw is prepared from, borrowed
/// read-only (a [`PrefixScene`](super::PrefixScene) borrows the state mutably).
#[derive(Clone, Copy)]
pub(crate) struct ContourScene<'a> {
    pub gpu: &'a crate::draw::SceneGpu,
    pub pipelines: &'a crate::renderer::ScenePipelines,
}

impl FrameRenderer {
    pub(crate) fn plan_contours(
        &mut self,
        encoding: ContourEncoding<'_>,
        scene: ContourScene<'_>,
        frame: &crate::frame::FrameUniform,
        plan: PassPlanMut<'_>,
        declaration: &mut FeatureDeclaration,
    ) -> Result<Option<crate::draw::ContourDraw>, FrameError> {
        let ContourScene {
            gpu: scene,
            pipelines,
        } = scene;
        let ContourEncoding { device, encoder } = encoding;
        let count = scene.contour_member_count();
        let mask = self.provision_contours(device, scene, count, plan.passes)?;
        self.chain
            .set_contours(device, mask.as_ref(), scene.contours())
            .map_err(|error| match error {
                worldrunner_render_post::PostError::Memory(refusal) => FrameError::Memory(refusal),
                error => FrameError::FeaturePreparation {
                    feature: "contour composite",
                    reason: error.to_string(),
                },
            })?;
        if let Some(composite) = self.chain.contour_composite() {
            let jitter = if self.post_requested.resolve.active_taa().is_some() {
                frame
                    .temporal
                    .map_or([0.0; 2], |temporal| temporal.jitter_pixels)
            } else {
                [0.0; 2]
            };
            composite
                .prepare(device, encoder, frame.animation_time_milliseconds, jitter)
                .map_err(|error| match error {
                    worldrunner_render_post::PostError::Memory(refusal) => {
                        FrameError::Memory(refusal)
                    }
                    error => FrameError::FeaturePreparation {
                        feature: "contour composite",
                        reason: error.to_string(),
                    },
                })?;
        }
        let draw = if count == 0 {
            None
        } else {
            Some(scene.prepare_contours(pipelines, frame)?)
        };
        self.contours
            .schedule(encoder, self.frame_slot, count, plan, declaration)?;
        Ok(draw)
    }

    fn provision_contours(
        &mut self,
        device: &wgpu::Device,
        scene: &crate::draw::SceneGpu,
        members: usize,
        passes: &[PassDeclaration],
    ) -> Result<Option<wgpu::Texture>, FrameError> {
        self.contours
            .validate(members, self.contour_format, passes)?;
        let depth = passes
            .iter()
            .find(|pass| pass.slot == worldrunner_render_post::PassSlot::Opaque)
            .and_then(|pass| pass.depth.as_ref());
        self.contours.provision(
            device,
            &scene.instances.census,
            self.frame_slot,
            members,
            depth,
        )
    }

    pub(crate) fn capture_contour_keys(
        &mut self,
        device: &wgpu::Device,
        scene: &crate::draw::SceneGpu,
        depth: &AttachmentView,
    ) -> Result<Vec<worldrunner_render_gpu::submission::capture::WriteKey>, FrameError> {
        let mut opaque = PassDeclaration::new(worldrunner_render_post::PassSlot::Opaque);
        opaque.depth = Some(super::attachment(depth.resource(), depth, true));
        let texture =
            self.provision_contours(device, scene, scene.contour_member_count(), &[opaque])?;
        self.capture_texture_keys(&texture.iter().collect::<Vec<_>>())
    }

    /// Last submitted visible ID image of the selected frame slot, in `R8Uint` at the
    /// scene depth's sample count. A configured table without member objects returns None.
    pub fn contour_target(&self) -> Option<wgpu::Texture> {
        self.contours.target(self.frame_slot)
    }

    pub fn contour_statistics(&self) -> crate::ContourStatistics {
        self.contour_target()
            .map_or_else(Default::default, |texture| crate::ContourStatistics {
                passes: 1,
                targets: 1,
                samples: texture.sample_count(),
            })
    }

    /// Captures exact IDs, with MSAA samples in horizontal lanes: x = sample * width + x.
    /// This allocates and records a capture-only pass, never resolves or averages IDs.
    /// Call after scene encoding in the same transaction, or after its submission.
    pub fn encode_contour_capture(
        &self,
        device: &wgpu::Device,
        encoder: &mut wgpu::CommandEncoder,
    ) -> Result<Option<worldrunner_render_gpu::census::Tracked<wgpu::Texture>>, FrameError> {
        self.contours
            .capture_source(encoder, self.frame_slot)?
            .map(|source| crate::contours::capture::encode(device, encoder, &source))
            .transpose()
    }
}
