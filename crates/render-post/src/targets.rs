use worldrunner_render_gpu::census::{MemoryCensus, ResourceClass, Tracked};

use crate::PostError;

/// Scene attachment contract. Exposure and display transforms are deliberately not implicit.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FrameConfig {
    pub size: [u32; 2],
    /// Presentation extent; `None` uses the scene extent.
    pub output_size: Option<[u32; 2]>,
    pub format: wgpu::TextureFormat,
    pub samples: u32,
}

impl FrameConfig {
    pub const fn new(size: [u32; 2], format: wgpu::TextureFormat, samples: u32) -> Self {
        Self {
            size,
            output_size: None,
            format,
            samples,
        }
    }

    /// Set an explicit internal extent while retaining the original output extent.
    #[must_use]
    pub fn with_render_extent(mut self, size: [u32; 2]) -> Self {
        self.output_size = Some(self.output_extent());
        self.size = size;
        self
    }

    pub const fn output_extent(self) -> [u32; 2] {
        match self.output_size {
            Some(size) => size,
            None => self.size,
        }
    }

    pub fn destination_audit_fixture(self) -> bool {
        self.size[0] == 64
            && self.size[1] == 64
            && self.output_extent()[0] == 64
            && self.output_extent()[1] == 64
            && self.format == wgpu::TextureFormat::Rgba16Float
            && self.samples == 1
    }

    /// Adapter capabilities are checked before any engine profile allocation.
    pub fn validate_adapter(self, adapter: &wgpu::Adapter) -> Result<(), PostError> {
        self.validate_extended(&adapter.limits())?;
        for format in [self.format, wgpu::TextureFormat::Depth32Float] {
            let features = adapter.get_texture_format_features(format);
            if !features.flags.sample_count_supported(self.samples) {
                return Err(PostError::SampleCount(self.samples));
            }
            if !features
                .allowed_usages
                .contains(wgpu::TextureUsages::RENDER_ATTACHMENT)
            {
                return Err(PostError::UnsupportedFormat(format));
            }
            if format == self.format
                && self.samples > 1
                && !features
                    .flags
                    .contains(wgpu::TextureFormatFeatureFlags::MULTISAMPLE_RESOLVE)
            {
                return Err(PostError::UnsupportedResolve(format));
            }
        }
        Ok(())
    }

    /// Structural checks plus the sample counts every device guarantees (1 and 4).
    pub fn validate(self, limits: &wgpu::Limits) -> Result<(), PostError> {
        self.validate_with(limits, false)
    }

    /// As [`Self::validate`], admitting 2 and 8 samples only when the device enabled
    /// `TEXTURE_ADAPTER_SPECIFIC_FORMAT_FEATURES`. Whether the adapter supports the
    /// count for this format is answered by [`Self::validate_adapter`].
    pub fn validate_device(self, device: &wgpu::Device) -> Result<(), PostError> {
        let extended = device
            .features()
            .contains(wgpu::Features::TEXTURE_ADAPTER_SPECIFIC_FORMAT_FEATURES);
        self.validate_with(&device.limits(), extended)
    }

    /// Checks that defer sample-count capability to adapter queries.
    pub(crate) fn validate_extended(self, limits: &wgpu::Limits) -> Result<(), PostError> {
        self.validate_with(limits, true)
    }

    fn validate_with(self, limits: &wgpu::Limits, extended_samples: bool) -> Result<(), PostError> {
        let output = self.output_extent();
        if self.size.contains(&0) || output.contains(&0) {
            return Err(PostError::EmptyExtent);
        }
        if output
            .iter()
            .zip(self.size)
            .any(|(&out, render)| out < render)
        {
            return Err(PostError::RenderExtent);
        }
        if output
            .iter()
            .any(|&side| side > limits.max_texture_dimension_2d)
        {
            return Err(PostError::TextureLimit {
                size: output,
                limit: limits.max_texture_dimension_2d,
            });
        }
        if !matches!(self.samples, 1 | 2 | 4 | 8) {
            return Err(PostError::SampleCount(self.samples));
        }
        if self.format.is_depth_stencil_format() {
            return Err(PostError::NonColorFormat(self.format));
        }
        let features = self
            .format
            .guaranteed_format_features(wgpu::Features::empty());
        if !features.allowed_usages.contains(
            wgpu::TextureUsages::RENDER_ATTACHMENT
                | wgpu::TextureUsages::TEXTURE_BINDING
                | wgpu::TextureUsages::COPY_SRC,
        ) || !(extended_samples || features.flags.sample_count_supported(self.samples))
        {
            return Err(PostError::UnsupportedFormat(self.format));
        }
        if self.samples > 1
            && !features
                .flags
                .contains(wgpu::TextureFormatFeatureFlags::MULTISAMPLE_RESOLVE)
        {
            return Err(PostError::UnsupportedResolve(self.format));
        }
        if !extended_samples
            && !wgpu::TextureFormat::Depth32Float
                .guaranteed_format_features(wgpu::Features::empty())
                .flags
                .sample_count_supported(self.samples)
        {
            return Err(PostError::SampleCount(self.samples));
        }
        Ok(())
    }
}

/// Depth allocation selected by the stock frame planner.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum SceneDepth {
    #[default]
    Independent,
    /// Single-sample prepass and forward share float depth and one ownership bit.
    Ownership,
}
impl SceneDepth {
    pub const fn format(self) -> wgpu::TextureFormat {
        match self {
            Self::Independent => wgpu::TextureFormat::Depth32Float,
            Self::Ownership => wgpu::TextureFormat::Depth32FloatStencil8,
        }
    }
    fn validate(self, samples: u32, features: wgpu::Features) -> Result<(), PostError> {
        if self == Self::Ownership
            && (samples != 1 || !features.contains(wgpu::Features::DEPTH32FLOAT_STENCIL8))
        {
            return Err(PostError::UnsupportedFormat(self.format()));
        }
        Ok(())
    }
}

/// Retains a sampleable resolved target and, optionally, its multisampled scene attachment.
#[derive(Debug)]
pub struct FrameTargets {
    config: FrameConfig,
    scene_depth: SceneDepth,
    texture: Tracked<wgpu::Texture>,
    resolved: wgpu::TextureView,
    multisampled: Option<(Tracked<wgpu::Texture>, wgpu::TextureView)>,
    depth: wgpu::TextureView,
    velocity: Option<(Tracked<wgpu::Texture>, wgpu::TextureView)>,
    temporal_mask: Option<(Tracked<wgpu::Texture>, wgpu::TextureView)>,
}

/// Optional attachments beside the resolved colour and depth.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct TargetOptions {
    /// The object-motion residual attachment for a TAA resolve.
    pub velocity: bool,
    /// The reactive and composition mask of temporal reconstruction.
    pub temporal_mask: bool,
}

/// Format of the temporal mask: reactive in the red channel, composition in the green channel,
/// both in `[0, 1]`.
pub const TEMPORAL_MASK_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rg8Unorm;

/// Format of the object-motion residual attachment, in uv units of the previous frame.
pub const VELOCITY_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rg16Float;

impl FrameTargets {
    /// Allocates the resolved colour and depth, the optional attachments `options` selects and
    /// the depth ownership allocation `scene_depth` selects.
    ///
    /// The velocity attachment sits beside the depth: same extent and sample count, never
    /// resolved (averaging the residuals of two objects has no meaning), and the TAA resolve
    /// reads it per sample. A host clears it to zero, which means "camera reprojection only".
    pub fn new(
        device: &wgpu::Device,
        config: FrameConfig,
        options: TargetOptions,
        scene_depth: SceneDepth,
    ) -> Result<Self, PostError> {
        Self::new_with_census(device, &MemoryCensus::new(), config, options, scene_depth)
    }

    /// Allocates the targets through `census`, holding the tracked textures until drop.
    pub fn new_with_census(
        device: &wgpu::Device,
        census: &MemoryCensus,
        config: FrameConfig,
        options: TargetOptions,
        scene_depth: SceneDepth,
    ) -> Result<Self, PostError> {
        config.validate_device(device)?;
        scene_depth.validate(config.samples, device.features())?;
        let texture = color_texture_with_census(
            device,
            census,
            "post resolved scene",
            config.size,
            config.format,
        )?;
        let resolved = texture.create_view(&wgpu::TextureViewDescriptor::default());
        let multisampled = (config.samples > 1)
            .then(|| -> Result<_, PostError> {
                let texture = census.create_texture(
                    device,
                    "post multisampled scene",
                    ResourceClass::RenderTarget,
                    &wgpu::TextureDescriptor {
                        label: Some("post multisampled scene"),
                        size: extent(config.size),
                        mip_level_count: 1,
                        sample_count: config.samples,
                        dimension: wgpu::TextureDimension::D2,
                        format: config.format,
                        usage: wgpu::TextureUsages::RENDER_ATTACHMENT
                            | wgpu::TextureUsages::TEXTURE_BINDING,
                        view_formats: &[],
                    },
                )?;
                let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
                Ok((texture, view))
            })
            .transpose()?;
        let depth = census
            .create_texture(
                device,
                "frame depth",
                ResourceClass::RenderTarget,
                &wgpu::TextureDescriptor {
                    label: Some("frame depth"),
                    size: extent(config.size),
                    mip_level_count: 1,
                    sample_count: config.samples,
                    dimension: wgpu::TextureDimension::D2,
                    format: scene_depth.format(),
                    usage: wgpu::TextureUsages::RENDER_ATTACHMENT
                        | wgpu::TextureUsages::TEXTURE_BINDING
                        | wgpu::TextureUsages::COPY_SRC,
                    view_formats: &[],
                },
            )?
            .create_view(&wgpu::TextureViewDescriptor {
                aspect: if scene_depth == SceneDepth::Ownership {
                    wgpu::TextureAspect::DepthOnly
                } else {
                    wgpu::TextureAspect::All
                },
                ..Default::default()
            });
        let velocity = options
            .velocity
            .then(|| -> Result<_, PostError> {
                let texture = census.create_texture(
                    device,
                    "frame velocity",
                    ResourceClass::RenderTarget,
                    &wgpu::TextureDescriptor {
                        label: Some("frame velocity"),
                        size: extent(config.size),
                        mip_level_count: 1,
                        sample_count: config.samples,
                        dimension: wgpu::TextureDimension::D2,
                        format: VELOCITY_FORMAT,
                        usage: wgpu::TextureUsages::RENDER_ATTACHMENT
                            | wgpu::TextureUsages::TEXTURE_BINDING
                            | wgpu::TextureUsages::COPY_SRC,
                        view_formats: &[],
                    },
                )?;
                let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
                Ok((texture, view))
            })
            .transpose()?;
        let temporal_mask = options
            .temporal_mask
            .then(|| mask_texture_with_census(device, census, config.size))
            .transpose()?;
        Ok(Self {
            config,
            scene_depth,
            texture,
            resolved,
            multisampled,
            depth,
            velocity,
            temporal_mask,
        })
    }

    /// The temporal mask, present only for targets built with `TargetOptions::temporal_mask`.
    pub fn temporal_mask(&self) -> Option<&wgpu::TextureView> {
        self.temporal_mask.as_ref().map(|(_, view)| view)
    }

    /// The texture behind [`Self::temporal_mask`].
    pub fn temporal_mask_texture(&self) -> Option<&wgpu::Texture> {
        self.temporal_mask.as_ref().map(|(texture, _)| &**texture)
    }

    /// Zero the temporal mask. A host calls this first in the frame, in the frame's own encoder and
    /// before any pass that writes the mask. Nothing is encoded when there is no mask.
    pub fn encode_mask_clear(&self, encoder: &mut wgpu::CommandEncoder) {
        let Some(mask) = self.temporal_mask() else {
            return;
        };
        let _pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("temporal mask clear"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: mask,
                resolve_target: None,
                depth_slice: None,
                ops: wgpu::Operations {
                    load: wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT),
                    store: wgpu::StoreOp::Store,
                },
            })],
            ..Default::default()
        });
    }

    /// Check a host-supplied mask texture against the internal extent of `config`: one sample,
    /// [`TEMPORAL_MASK_FORMAT`] and exactly the internal extent. Nothing is encoded.
    pub fn validate_temporal_mask(
        config: FrameConfig,
        texture: &wgpu::Texture,
    ) -> Result<(), PostError> {
        if texture.sample_count() != 1 {
            return Err(PostError::SampleCount(texture.sample_count()));
        }
        if texture.format() != TEMPORAL_MASK_FORMAT {
            return Err(PostError::UnsupportedFormat(texture.format()));
        }
        let actual = [texture.width(), texture.height()];
        if actual != config.size {
            return Err(PostError::MaskExtent {
                expected: config.size,
                actual,
            });
        }
        Ok(())
    }

    /// The velocity attachment, present only for targets built for a TAA resolve.
    pub fn velocity(&self) -> Option<&wgpu::TextureView> {
        self.velocity.as_ref().map(|(_, view)| view)
    }

    /// The texture behind [`Self::velocity`].
    pub fn velocity_texture(&self) -> Option<&wgpu::Texture> {
        self.velocity.as_ref().map(|(texture, _)| &**texture)
    }

    pub const fn scene_depth(&self) -> SceneDepth {
        self.scene_depth
    }

    /// Sampleable depth view. Ownership allocations select only the depth aspect;
    /// construct an all-aspect attachment from its texture to write stencil ownership.
    pub const fn depth(&self) -> &wgpu::TextureView {
        &self.depth
    }

    /// Resolve retained scene samples without altering their values.
    pub(crate) fn encode_resolve(
        &self,
        encoder: &mut wgpu::CommandEncoder,
        stamp: Option<&crate::timing::Stamp>,
    ) {
        if let Some(resolve) = self.resolve() {
            let _pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some(crate::PassId::Resolve.encoder_label().as_ref()),
                timestamp_writes: stamp.map(crate::timing::Stamp::render),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: self.scene(),
                    resolve_target: Some(resolve),
                    depth_slice: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Load,
                        store: wgpu::StoreOp::Store,
                    },
                })],
                ..Default::default()
            });
        }
    }

    pub const fn config(&self) -> FrameConfig {
        self.config
    }
    pub fn texture(&self) -> &wgpu::Texture {
        &self.texture
    }
    pub const fn resolved(&self) -> &wgpu::TextureView {
        &self.resolved
    }
    pub const fn scene(&self) -> &wgpu::TextureView {
        match &self.multisampled {
            Some((_, view)) => view,
            None => &self.resolved,
        }
    }
    pub const fn resolve(&self) -> Option<&wgpu::TextureView> {
        match self.multisampled {
            Some(_) => Some(&self.resolved),
            None => None,
        }
    }
}

fn mask_texture_with_census(
    device: &wgpu::Device,
    census: &MemoryCensus,
    size: [u32; 2],
) -> Result<(Tracked<wgpu::Texture>, wgpu::TextureView), PostError> {
    // COPY_DST lets a host seed the mask by copy as well as by drawing into it.
    let texture = census.create_texture(
        device,
        "frame temporal mask",
        ResourceClass::RenderTarget,
        &wgpu::TextureDescriptor {
            label: Some("frame temporal mask"),
            size: extent(size),
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: TEMPORAL_MASK_FORMAT,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT
                | wgpu::TextureUsages::TEXTURE_BINDING
                | wgpu::TextureUsages::COPY_SRC
                | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
        },
    )?;
    let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
    Ok((texture, view))
}

/// Common single-sample color allocation for authored intermediate and output resources.
/// Callers validate their extents before allocation (frame chains do this on construction/resize).
pub fn color_texture(
    device: &wgpu::Device,
    label: &str,
    size: [u32; 2],
    format: wgpu::TextureFormat,
) -> wgpu::Texture {
    device.create_texture(&wgpu::TextureDescriptor {
        label: Some(label),
        size: extent(size),
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT
            | wgpu::TextureUsages::TEXTURE_BINDING
            | wgpu::TextureUsages::COPY_SRC,
        view_formats: &[],
    })
}

/// Creates a common color texture through `census`, counted under `label` as a render target.
pub fn color_texture_with_census(
    device: &wgpu::Device,
    census: &MemoryCensus,
    label: &str,
    size: [u32; 2],
    format: wgpu::TextureFormat,
) -> Result<Tracked<wgpu::Texture>, PostError> {
    census
        .create_texture(
            device,
            label,
            ResourceClass::RenderTarget,
            &wgpu::TextureDescriptor {
                label: Some(label),
                size: extent(size),
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format,
                usage: wgpu::TextureUsages::RENDER_ATTACHMENT
                    | wgpu::TextureUsages::TEXTURE_BINDING
                    | wgpu::TextureUsages::COPY_SRC,
                view_formats: &[],
            },
        )
        .map_err(PostError::from)
}

pub(crate) const fn extent(size: [u32; 2]) -> wgpu::Extent3d {
    wgpu::Extent3d {
        width: size[0],
        height: size[1],
        depth_or_array_layers: 1,
    }
}

#[cfg(test)]
mod depth_allocation_tests {
    use super::SceneDepth;
    #[test]
    fn ownership_requires_single_sampling_and_enabled_stencil_depth() {
        let enabled = wgpu::Features::DEPTH32FLOAT_STENCIL8;
        assert!(SceneDepth::Ownership.validate(1, enabled).is_ok());
        assert!(
            SceneDepth::Ownership
                .validate(1, wgpu::Features::empty())
                .is_err()
        );
        for samples in [2, 4, 8] {
            assert!(SceneDepth::Ownership.validate(samples, enabled).is_err());
            assert!(
                SceneDepth::Independent
                    .validate(samples, wgpu::Features::empty())
                    .is_ok()
            );
        }
        assert_eq!(
            SceneDepth::Independent.format(),
            wgpu::TextureFormat::Depth32Float
        );
        assert_eq!(
            SceneDepth::Ownership.format(),
            wgpu::TextureFormat::Depth32FloatStencil8
        );
    }
}
