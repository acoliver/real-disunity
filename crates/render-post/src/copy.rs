mod checked;
use std::{
    ops::Range,
    sync::{Arc, OnceLock},
};

const COPY_GROUP: u32 = 0;
const COPY_BINDING: u32 = 0;
const COPY_VERTICES: Range<u32> = 0..3;
const COPY_INSTANCES: Range<u32> = 0..1;
type CopyObserver = std::sync::Arc<dyn Fn(&CopySource) + Send + Sync>;

use crate::{
    FrameTargets, FullscreenDescriptor, PostError, Resources, Stage, StageFactory, StageSet,
    StageTarget, fullscreen_pipeline,
};

/// No exposure, tone curve, bloom or filtering. The attachment format performs transfer encoding.
/// Nearest texel scaling also supports a differently sized native output surface.
/// Invalid output formats are reported by `StageFactory::build`, before any pipeline allocation.
#[derive(Clone, Debug)]
pub struct CopyOutput {
    format: wgpu::TextureFormat,
    bottom_first: bool,
    resources: Result<Arc<OnceLock<CopyResources>>, PostError>,
}

impl CopyOutput {
    pub fn new(device: &wgpu::Device, format: wgpu::TextureFormat) -> Self {
        Self {
            format,
            bottom_first: false,
            resources: validate_output(device, format).map(|()| Arc::new(OnceLock::new())),
        }
    }
    /// Nearest copy from a texture whose first stored row is the displayed bottom row.
    pub fn bottom_first(device: &wgpu::Device, format: wgpu::TextureFormat) -> Self {
        Self {
            bottom_first: true,
            ..Self::new(device, format)
        }
    }

    /// Validate source and destination before allocating targets or pipeline storage.
    pub fn validate_config(
        &self,
        device: &wgpu::Device,
        config: crate::FrameConfig,
    ) -> Result<(), PostError> {
        self.resources.as_ref().map_err(Clone::clone)?;
        if !is_float(config.format, device.features()) {
            return Err(PostError::CopySourceFormat(config.format));
        }
        Ok(())
    }
}

/// A bound nearest-copy draw for an executor-owned single-sample colour pass.
/// The caller declares the sampled resource and the destination format in its feature contract.
#[derive(Clone)]
pub struct CopySource {
    pipeline: wgpu::RenderPipeline,
    group: wgpu::BindGroup,
    bottom_first: bool,
    observed_binding: Option<ObservedBinding>,
    observer: Option<CopyObserver>,
}

#[derive(Clone)]
struct ObservedBinding {
    texture: wgpu::Texture,
    view: wgpu::TextureView,
    mip: u32,
    layer: u32,
    group: u32,
    binding: u32,
    vertices: Range<u32>,
    instances: Range<u32>,
    identity: std::sync::Arc<()>,
}

impl CopySource {
    pub fn record(&self, pass: &mut wgpu::RenderPass<'_>) {
        pass.set_pipeline(&self.pipeline);
        pass.set_bind_group(COPY_GROUP, &self.group, &[]);
        pass.draw(COPY_VERTICES.clone(), COPY_INSTANCES.clone());
        if let Some(observer) = &self.observer {
            observer(self);
        }
    }

    #[cfg(feature = "test-support")]
    pub fn record_stock_observed(
        &self,
        mut draw: crate::contracts::StockDraw<'_, '_, '_>,
        after: impl FnOnce(crate::contracts::StockCopyDraw<'_>),
    ) {
        let opened = draw.opened();
        let entry = draw.entry();
        self.record(draw.pass_mut());
        after(crate::contracts::StockCopyDraw::new(self, opened, entry));
    }

    #[cfg(feature = "test-support")]
    pub fn set_draw_observer(&mut self, observer: impl Fn(&Self) + Send + Sync + 'static) {
        self.observer = Some(std::sync::Arc::new(observer));
    }

    pub fn texture(&self) -> Option<&wgpu::Texture> {
        self.observed_binding
            .as_ref()
            .map(|binding| &binding.texture)
    }

    pub fn view(&self) -> Option<&wgpu::TextureView> {
        self.observed_binding.as_ref().map(|binding| &binding.view)
    }

    pub fn subresource(&self) -> Option<(u32, u32)> {
        self.observed_binding
            .as_ref()
            .map(|binding| (binding.mip, binding.layer))
    }

    pub fn draw_binding(&self) -> Option<(u32, u32, Range<u32>, Range<u32>)> {
        self.observed_binding.as_ref().map(|binding| {
            (
                binding.group,
                binding.binding,
                binding.vertices.clone(),
                binding.instances.clone(),
            )
        })
    }

    pub fn has_original_draw(&self) -> bool {
        self.draw_binding()
            == Some((
                COPY_GROUP,
                COPY_BINDING,
                COPY_VERTICES.clone(),
                COPY_INSTANCES.clone(),
            ))
    }

    pub const fn bottom_first(&self) -> bool {
        self.bottom_first
    }

    pub fn same_binding(&self, other: &Self) -> bool {
        self.observed_binding
            .as_ref()
            .zip(other.observed_binding.as_ref())
            .is_some_and(|(left, right)| std::sync::Arc::ptr_eq(&left.identity, &right.identity))
    }
}

impl CopyOutput {
    /// Binds a checked attachment subresource for a nearest-copy feature draw.
    /// Sampling an sRGB source decodes it to linear; the destination performs its transfer.
    ///
    /// # Errors
    /// Refuses multisampled or unsampleable sources and unsupported colour formats.
    pub fn source(
        &self,
        device: &wgpu::Device,
        source: &crate::AttachmentView,
    ) -> Result<CopySource, PostError> {
        if source.texture().sample_count() != 1
            || !source
                .texture()
                .usage()
                .contains(wgpu::TextureUsages::TEXTURE_BINDING)
        {
            return Err(PostError::CopySourceFormat(source.format()));
        }
        self.validate_config(
            device,
            crate::FrameConfig::new(source.size(), source.format(), 1),
        )?;
        let view = source.sampled_view();
        self.bind_source(
            device,
            &view,
            Some((
                source.texture(),
                source.resource().mip,
                source.resource().layer,
            )),
        )
    }

    fn bind_source(
        &self,
        device: &wgpu::Device,
        view: &wgpu::TextureView,
        source: Option<(&wgpu::Texture, u32, u32)>,
    ) -> Result<CopySource, PostError> {
        let resources = self.resources.as_ref().map_err(Clone::clone)?;
        let resources =
            resources.get_or_init(|| CopyResources::new(device, self.format, self.bottom_first));
        let group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("post copy source"),
            layout: &resources.layout,
            entries: &[wgpu::BindGroupEntry {
                binding: COPY_BINDING,
                resource: wgpu::BindingResource::TextureView(view),
            }],
        });
        #[cfg(feature = "test-support")]
        let observed_binding = source.map(|(texture, mip, layer)| ObservedBinding {
            texture: texture.clone(),
            view: view.clone(),
            mip,
            layer,
            group: COPY_GROUP,
            binding: COPY_BINDING,
            vertices: COPY_VERTICES.clone(),
            instances: COPY_INSTANCES.clone(),
            identity: std::sync::Arc::new(()),
        });
        #[cfg(not(feature = "test-support"))]
        let observed_binding = {
            let _ = source;
            None
        };
        Ok(CopySource {
            pipeline: resources.pipeline.clone(),
            group,
            bottom_first: self.bottom_first,
            observed_binding,
            observer: None,
        })
    }
}

#[derive(Clone, Debug)]
struct CopyResources {
    layout: wgpu::BindGroupLayout,
    pipeline: wgpu::RenderPipeline,
}

impl CopyResources {
    fn new(device: &wgpu::Device, format: wgpu::TextureFormat, bottom_first: bool) -> Self {
        let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("post copy source"),
            entries: &[wgpu::BindGroupLayoutEntry {
                binding: COPY_BINDING,
                visibility: wgpu::ShaderStages::FRAGMENT,
                ty: wgpu::BindingType::Texture {
                    sample_type: wgpu::TextureSampleType::Float { filterable: false },
                    view_dimension: wgpu::TextureViewDimension::D2,
                    multisampled: false,
                },
                count: None,
            }],
        });
        let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("post copy output"),
            source: wgpu::ShaderSource::Wgsl(include_str!("copy.wgsl").into()),
        });
        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("post copy output"),
            bind_group_layouts: &[Some(&layout)],
            immediate_size: 0,
        });
        let pipeline = fullscreen_pipeline(
            device,
            FullscreenDescriptor {
                label: Some("post copy output"),
                layout: &pipeline_layout,
                module: &module,
                vertex_entry: "vertex",
                fragment_entry: "fragment",
                format,
                constants: if bottom_first {
                    &[("bottom_first", 1.0)]
                } else {
                    &[]
                },
            },
        );
        Self { layout, pipeline }
    }
}

fn validate_output(device: &wgpu::Device, format: wgpu::TextureFormat) -> Result<(), PostError> {
    if !is_float(format, device.features())
        || !device.features().contains(format.required_features())
        || !format
            .guaranteed_format_features(device.features())
            .allowed_usages
            .contains(wgpu::TextureUsages::RENDER_ATTACHMENT)
    {
        return Err(PostError::CopyOutputFormat(format));
    }
    Ok(())
}

fn is_float(format: wgpu::TextureFormat, features: wgpu::Features) -> bool {
    // textureLoad and the non-filtering layout accept both filterable and unfilterable floats.
    matches!(
        format.sample_type(None, Some(features)),
        Some(wgpu::TextureSampleType::Float { .. })
    )
}

impl StageFactory for CopyOutput {
    fn validate_config(
        &self,
        device: &wgpu::Device,
        config: crate::FrameConfig,
    ) -> Result<(), PostError> {
        Self::validate_config(self, device, config)
    }
    /// Copies into a display-linear float intermediate, then composites contours into the output.
    fn build_contours(
        &self,
        device: &wgpu::Device,
        census: &worldrunner_render_gpu::census::MemoryCensus,
        targets: &FrameTargets,
        persistent: &Resources,
        _slot: usize,
        contour: &crate::ContourComposite,
    ) -> Result<StageSet, PostError> {
        self.validate_config(device, targets.config())?;
        let input = crate::targets::color_texture_with_census(
            device,
            census,
            "contour display input",
            targets.config().output_extent(),
            wgpu::TextureFormat::Rgba32Float,
        )?;
        let view = input.create_view(&wgpu::TextureViewDescriptor::default());
        // The copy pipeline's output format must match the intermediate, so build a float copy.
        let mut set = Self::new(device, wgpu::TextureFormat::Rgba32Float)
            .build(device, census, targets, persistent)?;
        if let crate::Operation::Fullscreen { target, .. } = &mut set.stages[0].operation {
            *target = StageTarget::Texture(view.clone());
        }
        contour.append(device, &mut set, &view, (self.format, StageTarget::Output))?;
        set.resources.textures.push(input);
        Ok(set)
    }
    fn build(
        &self,
        device: &wgpu::Device,
        _census: &worldrunner_render_gpu::census::MemoryCensus,
        targets: &FrameTargets,
        _: &Resources,
    ) -> Result<StageSet, PostError> {
        self.validate_config(device, targets.config())?;
        let source = self.bind_source(device, targets.resolved(), None)?;
        Ok(StageSet {
            stages: vec![Stage::fullscreen(
                crate::StageId::new("post copy output", 0),
                &source.pipeline,
                &[&source.group],
                StageTarget::Output,
            )],
            resources: Resources::default(),
        })
    }
}
