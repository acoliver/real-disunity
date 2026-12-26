//! Stock paired depth. Relief reuse requires the shared single-sample receiver producer.
use super::FrameRenderer;
use crate::{
    draw::SceneGpu,
    renderer::depth::DepthMode,
    scene_metadata::{Geometry, SceneMetadata},
};
use worldrunner_render_gpu::submission::SubmissionAuthority;
use worldrunner_render_plan::{SceneSsao, SceneSsr};
use worldrunner_render_post::{AttachmentView, FrameConfig, FrameError, SceneDepth};
#[cfg(test)]
mod test_hooks;

/// The prepass metadata a stock frame owns.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Prepass {
    /// Occlusion computed with these settings every frame: SSAO receivers sample it, and
    /// enabled reflections read it as application occlusion (neutral settings without SSAO).
    Occlusion(SceneSsao),
    /// Only shadow depth fitting reads the prepass. The frame runs the prepass and level 0 of
    /// the depth hierarchy, receivers bind the constant neutral occlusion, and further stages
    /// run only when another feature of the frame declares a read of them.
    DepthOnly,
}

impl Prepass {
    pub(super) fn metadata(
        self,
        device: &wgpu::Device,
        authority: &SubmissionAuthority,
        size: [u32; 2],
    ) -> Result<SceneMetadata, FrameError> {
        match self {
            Self::Occlusion(settings) => SceneMetadata::new(device, size, settings),
            Self::DepthOnly => SceneMetadata::depth_only(device, authority, size),
        }
    }
}

/// The metadata a stock frame owns: the requested SSAO, otherwise neutral occlusion when
/// enabled reflections draw the depth and normal prepass, otherwise the depth alone when shadow
/// depth fitting does. The owner decides scene depth ownership, so Opaque reuses whichever
/// consumer's prepass depth. None draws no prepass.
pub(super) fn prepass_metadata(
    ssao: Option<SceneSsao>,
    ssr: Option<&SceneSsr>,
    depth_fitting: bool,
) -> Option<Prepass> {
    if let Some(settings) = ssao {
        Some(Prepass::Occlusion(settings))
    } else if ssr.is_some_and(|ssr| ssr.enabled) {
        Some(Prepass::Occlusion(crate::ssr::neutral_ao()))
    } else {
        depth_fitting.then_some(Prepass::DepthOnly)
    }
}

pub(super) fn allocation(
    features: wgpu::Features,
    config: FrameConfig,
    complete_prepass: bool,
) -> SceneDepth {
    if config.samples == 1
        && complete_prepass
        && features.contains(wgpu::Features::DEPTH32FLOAT_STENCIL8)
    {
        SceneDepth::Ownership
    } else {
        SceneDepth::Independent
    }
}

pub(crate) fn mode(samples: u32, paired: bool, relief: bool) -> DepthMode {
    match (samples, paired, relief) {
        (1, true, false) => DepthMode::Reuse,
        (1, true, true) => DepthMode::Shared,
        _ => DepthMode::Independent,
    }
}

/// Checks one of the two textures `prepare_metadata_depth` can select for the prepass depth.
fn check_depth_destination(
    size: [u32; 2],
    resource: worldrunner_render_post::ResourceRef,
    texture: &wgpu::Texture,
    format: wgpu::TextureFormat,
) -> Result<(), FrameError> {
    let view = AttachmentView::new(resource, texture)?;
    if view.format() != format {
        return Err(FrameError::AttachmentView(resource));
    }
    crate::draw::GbufferFrame::check_view(size, &view)
}

impl FrameRenderer {
    pub(crate) fn check_stock_route(
        &self,
        gpu: &SceneGpu,
        size: [u32; 2],
        samples: u32,
    ) -> Result<(), FrameError> {
        self.check_route_basics(gpu, size, samples)?;
        if gpu.uses_frame_depth() {
            let source = self.ssao.as_ref().ok_or(FrameError::MissingPass(
                worldrunner_render_post::PassEntry::new(
                    worldrunner_render_post::PassSlot::DepthNormalPrepass,
                ),
            ))?;
            crate::draw::GbufferFrame::from_metadata(size, source)?;
        }
        Ok(())
    }

    pub(crate) fn check_fitted_route(
        &self,
        gpu: &SceneGpu,
        size: [u32; 2],
        samples: u32,
    ) -> Result<(), FrameError> {
        self.check_route_basics(gpu, size, samples)
    }

    pub(crate) fn check_suffix_route(
        &self,
        gpu: &SceneGpu,
        encoder: &wgpu::CommandEncoder,
        size: [u32; 2],
        samples: u32,
    ) -> Result<(), FrameError> {
        self.check_route_basics(gpu, size, samples)?;
        if gpu.uses_frame_depth() && self.ssao.is_none() {
            let prefix = self.chain.geometry_prefix_plan(encoder)?.ok_or(
                worldrunner_render_post::FrameError::MissingPass(
                    worldrunner_render_post::PassEntry::new(
                        worldrunner_render_post::PassSlot::DepthNormalPrepass,
                    ),
                ),
            )?;
            crate::draw::GbufferFrame::from_passes(size, &prefix.entries.declared(), prefix.views)?;
        }
        Ok(())
    }

    fn check_route_basics(
        &self,
        gpu: &SceneGpu,
        size: [u32; 2],
        samples: u32,
    ) -> Result<(), FrameError> {
        if !gpu.uses_frame_depth() {
            return Ok(());
        }
        gpu.check_route_options()?;
        gpu.refuse_multisampled_route(samples)?;
        if self.targets().config().samples != samples {
            return Err(FrameError::AttachmentContract(
                worldrunner_render_post::PassEntry::new(
                    worldrunner_render_post::PassSlot::DeferredGbuffer,
                ),
            ));
        }
        if let Some(source) = &self.ssao {
            crate::draw::GbufferFrame::from_metadata(size, source)?;
            if self.targets().scene_depth() == SceneDepth::Ownership {
                check_depth_destination(
                    size,
                    worldrunner_render_post::ResourceRef::new("scene depth"),
                    self.targets().depth().texture(),
                    wgpu::TextureFormat::Depth32FloatStencil8,
                )?;
                check_depth_destination(
                    size,
                    crate::frame::metadata::FrameProduct::prepass_depth().resource(),
                    &source.independent_depth,
                    wgpu::TextureFormat::Depth32Float,
                )?;
            }
        }
        Ok(())
    }

    pub(crate) fn share_metadata_depth(&mut self, device: &wgpu::Device) {
        if self.targets().scene_depth() == SceneDepth::Ownership {
            let depth = self.targets().depth().texture().clone();
            if let Some(screen) = &mut self.ssao {
                screen.share_depth(device, &depth);
            }
        }
    }

    pub(crate) fn prepare_metadata_depth(&mut self, device: &wgpu::Device, gpu: &SceneGpu) {
        if self.targets().scene_depth() != SceneDepth::Ownership {
            return;
        }
        if gpu.has_relief()
            && self
                .ssao
                .as_ref()
                .is_none_or(|screen| screen.receiver.is_none())
        {
            if let Some(screen) = &mut self.ssao
                && screen.depth.format().has_stencil_aspect()
            {
                let depth = screen.independent_depth.clone();
                screen.share_depth(device, &depth);
            }
        } else {
            self.share_metadata_depth(device);
        }
    }

    pub(crate) fn forward_depth(&self, gpu: &SceneGpu, depth: &AttachmentView) -> DepthMode {
        #[cfg(test)]
        if let Some(reference) = self.receiver_reference {
            return reference.depth();
        }
        if !depth.format().has_stencil_aspect() {
            return DepthMode::Independent;
        }
        let paired = self
            .ssao
            .as_ref()
            .is_some_and(|screen| screen.depth == *depth.texture());
        if paired {
            let local_receivers = self
                .ssao
                .as_ref()
                .is_none_or(|screen| screen.receiver.is_none());
            mode(
                depth.texture().sample_count(),
                true,
                gpu.has_relief() && local_receivers,
            )
        } else {
            DepthMode::Shared
        }
    }

    pub(crate) fn color_pipelines(
        &self,
        base: &crate::renderer::ScenePipelines,
        depth: DepthMode,
    ) -> crate::renderer::ScenePipelines {
        self.ssao
            .as_ref()
            .and_then(|screen| screen.geometry.forward.as_ref())
            .map_or(base, |(pipelines, _)| pipelines)
            .for_depth(depth)
    }

    pub(crate) fn geometry_for_depth(&self, depth: DepthMode) -> Option<Geometry> {
        self.ssao
            .as_ref()
            .map(|screen| screen.geometry_for_depth(depth))
    }

    pub(crate) fn route_depth_resource(
        &self,
        opaque: &AttachmentView,
        source: Option<&AttachmentView>,
    ) -> Result<worldrunner_render_post::ResourceRef, worldrunner_render_post::FrameError> {
        if let Some(source) = source
            && source.texture() == opaque.texture()
        {
            if source.resource().mip != opaque.resource().mip
                || source.resource().layer != opaque.resource().layer
            {
                return Err(worldrunner_render_post::FrameError::AttachmentView(
                    opaque.resource(),
                ));
            }
            return Ok(source.resource());
        }
        Ok(self.scene_depth_resource(opaque))
    }

    pub(crate) fn validate_route_depth(
        &self,
        gpu: &SceneGpu,
        size: [u32; 2],
        encoder: &wgpu::CommandEncoder,
        depth: &AttachmentView,
    ) -> Result<(), worldrunner_render_post::FrameError> {
        if !gpu.uses_frame_depth() {
            return Ok(());
        }
        let frame = self.gbuffer_frame(gpu, size, Some(encoder))?;
        self.route_depth_resource(depth, frame.depth.as_ref())?;
        Ok(())
    }

    pub(crate) fn scene_depth_resource(
        &self,
        depth: &AttachmentView,
    ) -> worldrunner_render_post::ResourceRef {
        let external = self.ssao.as_ref().is_some_and(|screen| {
            screen.depth.format() == wgpu::TextureFormat::Depth32FloatStencil8
                && screen.depth != *depth.texture()
        });
        super::attachment_resource(
            if external {
                "external scene depth"
            } else {
                "scene depth"
            },
            depth,
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn object_effects_own_metadata_exactly_when_the_frame_draws_a_prepass() {
        use crate::object::contexts::enumeration::{ObjectEffects, ReflectionForward};
        let ssr = SceneSsr::default();
        assert!(ssr.enabled, "the stock reflection settings are enabled");
        for ssao in [false, true] {
            for reflections in [false, true] {
                for depth_fitting in [false, true] {
                    let effects = ObjectEffects {
                        taa_velocity: false,
                        ssao,
                        reflections: reflections.then_some(ReflectionForward {
                            application_ao: false,
                        }),
                        receivers: false,
                        depth_fitting,
                    };
                    let drawn = prepass_metadata(
                        ssao.then(crate::ssr::neutral_ao),
                        reflections.then_some(&ssr),
                        depth_fitting,
                    )
                    .is_some();
                    assert_eq!(effects.metadata(), drawn, "{effects:?}");
                }
            }
        }
    }
    #[test]
    fn combined_depth_fits_the_existing_two_float_depth_budget() {
        use worldrunner_render_gpu::configuration::AllocationSet;
        let limits = wgpu::Limits::default();
        let mut old = AllocationSet::default();
        old.texture(
            "depth",
            [65, 49, 1],
            wgpu::TextureFormat::Depth32Float,
            [1, 1],
            2,
        );
        let mut shared = AllocationSet::default();
        shared.texture(
            "depth ownership",
            [65, 49, 1],
            SceneDepth::Ownership.format(),
            [1, 1],
            1,
        );
        assert_eq!(
            old.validate(&limits).unwrap(),
            shared.validate(&limits).unwrap()
        );
    }

    /// Shadow depth fitting draws the prepass even when no screen effect asks for it, so the
    /// frame must own that prepass and pair its depth with Opaque, as SSAO and SSR frames do.
    /// Nothing samples occlusion in that frame, so it owns the depth alone, while enabled
    /// reflections keep the computed neutral occlusion their application AO reads.
    #[test]
    fn depth_fitting_alone_owns_the_prepass_and_pairs_its_depth_with_opaque() {
        let features = wgpu::Features::DEPTH32FLOAT_STENCIL8;
        let single = FrameConfig::new([65, 49], wgpu::TextureFormat::Rgba16Float, 1);
        let disabled = SceneSsr {
            enabled: false,
            ..Default::default()
        };
        let fitting = prepass_metadata(None, Some(&disabled), true);
        assert_eq!(fitting, Some(Prepass::DepthOnly));
        assert_eq!(prepass_metadata(None, None, true), fitting);
        assert_eq!(
            allocation(features, single, fitting.is_some()),
            SceneDepth::Ownership
        );
        let neutral = Some(Prepass::Occlusion(crate::ssr::neutral_ao()));
        assert_eq!(
            prepass_metadata(None, Some(&SceneSsr::default()), false),
            neutral
        );
        assert_eq!(
            prepass_metadata(None, Some(&SceneSsr::default()), true),
            neutral
        );
        let requested = SceneSsao {
            sample_count: 16,
            ..crate::ssr::neutral_ao()
        };
        assert_eq!(
            prepass_metadata(Some(requested), None, true),
            Some(Prepass::Occlusion(requested))
        );
        assert_eq!(prepass_metadata(None, Some(&disabled), false), None);
        assert_eq!(allocation(features, single, false), SceneDepth::Independent);
        let multisampled = FrameConfig::new([65, 49], wgpu::TextureFormat::Rgba16Float, 4);
        assert_eq!(
            allocation(features, multisampled, fitting.is_some()),
            SceneDepth::Independent
        );
    }

    #[test]
    fn reuse_requires_complete_paired_single_sample_geometry_without_unproved_relief() {
        assert_eq!(mode(1, true, false), DepthMode::Reuse);
        assert_eq!(mode(1, true, true), DepthMode::Shared);
        for samples in [1, 2, 4, 8] {
            assert_eq!(mode(samples, false, false), DepthMode::Independent);
            assert_eq!(mode(samples, false, true), DepthMode::Independent);
            if samples > 1 {
                assert_eq!(mode(samples, true, false), DepthMode::Independent);
            }
        }
    }
}
