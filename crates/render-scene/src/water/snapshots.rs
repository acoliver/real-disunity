use crate::frame::FrameUniform;
use crate::frame::metadata::FrameProduct;
use crate::shader::rewrite::ShaderRewrite;
use worldrunner_render_post::{DrawContext, PrepareContext, PreparedFeature};

/// The name of the opaque colour snapshot in the frame's plan.
pub(crate) const COLOR: &str = "opaque snapshot color";
/// The name of the linear view-space depth snapshot in the frame's plan.
pub(crate) const LINEAR_DEPTH: &str = "opaque snapshot depth";
/// The name of the device depth snapshot in the frame's plan.
pub(crate) const DEVICE_DEPTH: &str = "opaque snapshot device depth";
/// The name of the post-water depth in the frame's plan: the frame's depth after the stock water,
/// as positive view-space metres.
pub(crate) const POST_WATER_DEPTH: &str = "post-water depth";
pub(crate) const BEFORE_ALPHA_DEPTH: &str = "reflection depth before mesh alpha";
/// The name of the post-water device depth in the frame's plan.
pub(crate) const POST_WATER_DEVICE_DEPTH: &str = "post-water device depth";

pub(crate) struct SnapshotFeature {
    pub snapshots: Snapshots,
    pub frame: FrameUniform,
    pub color_source: Option<wgpu::BindGroup>,
    pub depth_source: Option<wgpu::BindGroup>,
    /// Whether the depth snapshot pass also writes the device depth copy.
    pub device_depth: bool,
    /// Whether the post-water depth pass also writes the post-water device depth copy.
    pub final_device_depth: bool,
}
const _: () = worldrunner_render_post::assert_send_sync::<SnapshotFeature>();
impl PreparedFeature for SnapshotFeature {
    fn prepare(&mut self, _: &mut PrepareContext<'_>) -> Result<(), FrameError> {
        Ok(())
    }
    fn commit(&mut self, context: &mut PrepareContext<'_>) {
        let bytes: Vec<_> = [
            self.frame.view_projection,
            self.frame.view,
            self.frame.view_projection.inverse(),
        ]
        .into_iter()
        .flat_map(|matrix| matrix.to_cols_array())
        .flat_map(f32::to_le_bytes)
        .collect();
        context.upload_buffer(&self.snapshots.uniform, 0, &bytes);
    }
    fn draw(
        &self,
        context: &DrawContext,
        pass: &mut wgpu::RenderPass<'_>,
    ) -> worldrunner_render_post::DrawRecord {
        pass.set_pipeline(self.pipeline(context.slot));
        let source = if context.slot == PassSlot::AfterOpaqueSnapshot {
            &self.color_source
        } else {
            &self.depth_source
        };
        pass.set_bind_group(0, source.as_ref().expect("scheduled snapshot input"), &[]);
        pass.draw(0..3, 0..1);
        worldrunner_render_post::DrawRecord::none()
    }
}

use worldrunner_render_post::{
    AttachmentView, FeatureDeclaration, FrameConfig, FrameError, PassDeclaration, PassSlot,
    ResourceRef,
};

impl SnapshotFeature {
    /// The pipeline that writes the pass of `slot`: the one with the device depth as its second
    /// target when the frame asked for that companion and the bank holds it.
    fn pipeline(&self, slot: PassSlot) -> &wgpu::RenderPipeline {
        let snapshots = &self.snapshots;
        let companion = match slot {
            PassSlot::AfterOpaqueSnapshot => return &snapshots.color_pipeline,
            PassSlot::AfterOpaqueDepth => self.device_depth.then_some(&snapshots.device_depth),
            PassSlot::AfterWaterDepth => self
                .final_device_depth
                .then_some(&snapshots.final_device_depth),
            _ => None,
        };
        companion
            .and_then(Option::as_ref)
            .map_or(&snapshots.depth_pipeline, |depth| &depth.pipeline)
    }
}

/// Each admitted slot owns its snapshots. Encoder-ordered writes precede all readers.
#[derive(Clone, Debug)]
pub(crate) struct Snapshots {
    pub color: wgpu::Texture,
    pub color_view: wgpu::TextureView,
    /// The linear depth snapshot. Allocated when a pass writes it, so a frame that reads none
    /// of it holds none.
    pub(crate) linear_depth: Option<SnapshotTarget>,
    /// The post-water depth. Allocated when a pass writes it.
    pub(crate) post_water_depth: Option<SnapshotTarget>,
    pub before_alpha: Option<wgpu::Texture>,
    /// The depth buffer's own values, `R32Float`. Present only when a game reads them, so a frame
    /// without such a game allocates none.
    pub device_depth: Option<DeviceDepth>,
    /// The post-water depth's own values, `R32Float`. Present only when a game reads them.
    pub final_device_depth: Option<DeviceDepth>,
    pub uniform: wgpu::Buffer,
    pub size: [u32; 2],
    pub samples: u32,
    pub color_pipeline: wgpu::RenderPipeline,
    pub depth_pipeline: wgpu::RenderPipeline,
}
/// One snapshot pass: where it runs, what it writes and from what, and the device depth copy it
/// also writes when the frame asked for one.
#[derive(Clone, Copy)]
struct PlannedPass<'a> {
    slot: PassSlot,
    name: &'static str,
    texture: Option<&'a wgpu::Texture>,
    source: Option<&'a AttachmentView>,
    companion: Option<DeviceDepthCopy<'a>>,
}
/// The device depth copy that a depth snapshot pass also writes, named in the frame's plan.
#[derive(Clone, Copy)]
struct DeviceDepthCopy<'a> {
    /// The name of the copy's resource.
    name: &'static str,
    /// The slot's allocated copy, absent when the frame did not allocate it.
    held: &'a Option<DeviceDepth>,
}

/// The device depth copy of one frame slot, and the pass that writes it beside the linear depth.
#[derive(Clone, Debug)]
pub(crate) struct DeviceDepth {
    pub texture: wgpu::Texture,
    pub view: wgpu::TextureView,
    pub pipeline: wgpu::RenderPipeline,
}

#[derive(Clone, Debug)]
pub(crate) struct SnapshotTarget {
    pub texture: wgpu::Texture,
    pub view: wgpu::TextureView,
}

impl SnapshotTarget {
    fn new(device: &wgpu::Device, size: [u32; 2]) -> Self {
        let texture = depth_texture(device, size);
        let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
        Self { texture, view }
    }
}

fn depth_texture(device: &wgpu::Device, size: [u32; 2]) -> wgpu::Texture {
    crate::ssao::passes::texture(device, size, wgpu::TextureFormat::R32Float)
}

impl Snapshots {
    pub(crate) fn ensure_before_alpha_depth(&mut self, device: &wgpu::Device, config: FrameConfig) {
        self.before_alpha.get_or_insert_with(|| {
            crate::ssao::passes::texture(device, config.size, wgpu::TextureFormat::R32Float)
        });
    }

    /// The linear depth snapshot. A pass that writes it finds it allocated by its frame.
    pub(crate) fn depth(&self) -> &wgpu::Texture {
        &self
            .linear_depth
            .as_ref()
            .expect("the linear depth snapshot is allocated for a pass that writes it")
            .texture
    }

    /// The post-water depth. A pass that writes it finds it allocated by its frame.
    pub(crate) fn final_depth(&self) -> &wgpu::Texture {
        &self
            .post_water_depth
            .as_ref()
            .expect("the post-water depth is allocated for a pass that writes it")
            .texture
    }

    /// Allocates the linear and post-water depths that a frame asks for and does not hold yet.
    pub(crate) fn ensure_depths(
        &mut self,
        device: &wgpu::Device,
        config: FrameConfig,
        linear: bool,
        post_water: bool,
    ) {
        if linear {
            self.linear_depth
                .get_or_insert_with(|| SnapshotTarget::new(device, config.size));
        }
        if post_water {
            self.post_water_depth
                .get_or_insert_with(|| SnapshotTarget::new(device, config.size));
        }
    }

    /// A bank of the same size and format that holds the depths this one holds.
    pub(crate) fn resized(&self, device: &wgpu::Device, config: FrameConfig) -> Self {
        Self::with_depths(
            device,
            config,
            self.linear_depth.is_some(),
            self.post_water_depth.is_some(),
        )
    }

    /// These snapshots with the device depth copies asked for, `opaque` for the opaque depth and
    /// `post_water` for the post-water depth. Each is allocated once, and a copy the snapshots
    /// already hold or one not asked for is left as it is. A depth pass then writes its copy beside
    /// its linear depth: the nearest sample of each pixel in the engine's depth convention, where
    /// depth is not reversed, so the nearest is the smallest. Both passes write their copy with
    /// the one pipeline, so the first copy of either kind builds it.
    #[must_use]
    pub fn with_device_depths(
        &self,
        device: &wgpu::Device,
        opaque: bool,
        post_water: bool,
    ) -> Self {
        let missing = |asked: bool, held: &Option<DeviceDepth>| asked && held.is_none();
        if !missing(opaque, &self.device_depth) && !missing(post_water, &self.final_device_depth) {
            return self.clone();
        }
        let pipeline = self
            .device_depth
            .iter()
            .chain(&self.final_device_depth)
            .next()
            .map_or_else(
                || {
                    let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
                        label: Some("opaque snapshot"),
                        source: wgpu::ShaderSource::Wgsl(snapshot_source(self.samples).into()),
                    });
                    device_depth_pipeline(device, &module, &self.depth_pipeline)
                },
                |held| held.pipeline.clone(),
            );
        let copy = |asked: bool, held: &Option<DeviceDepth>| {
            if missing(asked, held) {
                let texture =
                    crate::ssao::passes::texture(device, self.size, wgpu::TextureFormat::R32Float);
                let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
                Some(DeviceDepth {
                    texture,
                    view,
                    pipeline: pipeline.clone(),
                })
            } else {
                held.clone()
            }
        };
        Self {
            device_depth: copy(opaque, &self.device_depth),
            final_device_depth: copy(post_water, &self.final_device_depth),
            ..self.clone()
        }
    }

    /// A colour-only bank. Depth products are allocated from the frame's snapshot request.
    pub fn new(device: &wgpu::Device, config: FrameConfig) -> Self {
        Self::with_depths(device, config, false, false)
    }

    /// The textures `request` writes, or an error naming one this bank does not hold.
    pub(crate) fn requested_textures(
        &self,
        request: super::planning::SnapshotRequest,
    ) -> Result<Vec<&wgpu::Texture>, FrameError> {
        let linear = self.linear_depth.as_ref().map(|held| &held.texture);
        let post_water = self.post_water_depth.as_ref().map(|held| &held.texture);
        let device = self.device_depth.as_ref().map(|held| &held.texture);
        let final_device = self.final_device_depth.as_ref().map(|held| &held.texture);
        [
            (
                request.color,
                Some(&self.color),
                "the opaque colour snapshot is not allocated",
            ),
            (
                request.depths.linear,
                linear,
                "the linear depth snapshot is not allocated",
            ),
            (
                request.depths.post_water,
                post_water,
                "the post-water depth snapshot is not allocated",
            ),
            (
                request.depths.before_alpha,
                self.before_alpha.as_ref(),
                "the before-alpha depth snapshot is not allocated",
            ),
            (
                request.device.opaque,
                device,
                "the device depth snapshot is not allocated",
            ),
            (
                request.device.post_water,
                final_device,
                "the post-water device depth snapshot is not allocated",
            ),
        ]
        .into_iter()
        .filter(|(requested, ..)| *requested)
        .map(|(_, texture, missing)| texture.ok_or(FrameError::UnsupportedEffect(missing)))
        .collect()
    }

    /// A bank whose linear and post-water depths are allocated only when `linear` and
    /// `post_water` ask for them. [`Self::ensure_depths`] allocates one later.
    pub(crate) fn with_depths(
        device: &wgpu::Device,
        config: FrameConfig,
        linear: bool,
        post_water: bool,
    ) -> Self {
        let source = snapshot_source(config.samples);
        let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("opaque snapshot"),
            source: wgpu::ShaderSource::Wgsl(source.into()),
        });
        let (color_pipeline, depth_pipeline) = pipelines(device, &module, config.samples);
        let view =
            |texture: &wgpu::Texture| texture.create_view(&wgpu::TextureViewDescriptor::default());
        let color =
            crate::ssao::passes::texture(device, config.size, wgpu::TextureFormat::Rgba16Float);
        Self {
            color_view: view(&color),
            color,
            linear_depth: linear.then(|| SnapshotTarget::new(device, config.size)),
            post_water_depth: post_water.then(|| SnapshotTarget::new(device, config.size)),
            before_alpha: None,
            device_depth: None,
            final_device_depth: None,
            uniform: device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("water frame"),
                size: 304,
                usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            }),
            size: config.size,
            samples: config.samples,
            color_pipeline,
            depth_pipeline,
        }
    }
    pub fn source_group(
        &self,
        device: &wgpu::Device,
        source: &AttachmentView,
        depth: bool,
    ) -> wgpu::BindGroup {
        let pipeline = if depth {
            &self.depth_pipeline
        } else {
            &self.color_pipeline
        };
        let depth_view = depth.then(|| {
            source.texture().create_view(&wgpu::TextureViewDescriptor {
                aspect: wgpu::TextureAspect::DepthOnly,
                dimension: Some(wgpu::TextureViewDimension::D2),
                base_mip_level: source.resource().mip,
                mip_level_count: Some(1),
                base_array_layer: source.resource().layer,
                array_layer_count: Some(1),
                ..Default::default()
            })
        });
        device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("opaque snapshot sources"),
            layout: &pipeline.get_bind_group_layout(0),
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: self.uniform.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: if depth { 2 } else { 1 },
                    resource: wgpu::BindingResource::TextureView(
                        depth_view.as_ref().unwrap_or_else(|| source.view()),
                    ),
                },
            ],
        })
    }
    pub fn schedule(
        &self,
        passes: &mut Vec<PassDeclaration>,
        views: &mut Vec<AttachmentView>,
        request: super::planning::SnapshotRequest,
        color: Option<&AttachmentView>,
        depth: Option<&AttachmentView>,
    ) -> Result<FeatureDeclaration, FrameError> {
        let mut declaration = FeatureDeclaration {
            passes: Vec::new(),
            effects: Vec::new(),
        };
        for planned in self.planned_passes(request, color, depth) {
            let (pass, feature) = self.snapshot_pass(planned, views)?;
            passes.push(pass);
            declaration.passes.push(feature);
        }
        Ok(declaration)
    }

    /// The snapshot passes `request` asks for, in frame order.
    fn planned_passes<'a>(
        &'a self,
        request: super::planning::SnapshotRequest,
        color: Option<&'a AttachmentView>,
        depth: Option<&'a AttachmentView>,
    ) -> Vec<PlannedPass<'a>> {
        let mut planned = Vec::new();
        if request.color {
            planned.push(PlannedPass {
                slot: PassSlot::AfterOpaqueSnapshot,
                name: COLOR,
                texture: Some(&self.color),
                source: color,
                companion: None,
            });
        }
        if request.depths.linear {
            planned.push(PlannedPass {
                slot: PassSlot::AfterOpaqueDepth,
                name: LINEAR_DEPTH,
                texture: self.linear_depth.as_ref().map(|target| &target.texture),
                source: depth,
                companion: request.device.opaque.then_some(DeviceDepthCopy {
                    name: DEVICE_DEPTH,
                    held: &self.device_depth,
                }),
            });
        }
        if request.depths.post_water {
            planned.push(PlannedPass {
                slot: PassSlot::AfterWaterDepth,
                name: POST_WATER_DEPTH,
                texture: self.post_water_depth.as_ref().map(|target| &target.texture),
                source: depth,
                companion: request.device.post_water.then_some(DeviceDepthCopy {
                    name: POST_WATER_DEVICE_DEPTH,
                    held: &self.final_device_depth,
                }),
            });
        }
        if request.depths.before_alpha {
            planned.push(PlannedPass {
                slot: PassSlot::BeforeAlphaDepth,
                name: BEFORE_ALPHA_DEPTH,
                texture: self.before_alpha.as_ref(),
                source: depth,
                companion: None,
            });
        }
        planned
    }

    /// Declares one snapshot pass and adds the views it attaches to `views`.
    fn snapshot_pass(
        &self,
        planned: PlannedPass<'_>,
        views: &mut Vec<AttachmentView>,
    ) -> Result<(PassDeclaration, worldrunner_render_post::FeaturePass), FrameError> {
        let PlannedPass {
            slot,
            name,
            texture,
            source,
            companion,
        } = planned;
        let texture = texture.ok_or(FrameError::UnsupportedEffect(
            "a requested snapshot is not allocated",
        ))?;
        let source = source.ok_or(FrameError::UnsupportedEffect(
            "a requested snapshot has no source attachment",
        ))?;
        let resource = ResourceRef::new(name);
        let view = match name {
            LINEAR_DEPTH => FrameProduct::opaque_depth(self.samples).attachment(texture)?,
            POST_WATER_DEPTH => FrameProduct::final_depth(self.samples).attachment(texture)?,
            _ => AttachmentView::new(resource, texture)?,
        };
        let mut pass = PassDeclaration::new(slot);
        pass.color = Some(crate::compositor::attachment(resource, &view, false));
        views.push(view);
        let mut feature = FeatureDeclaration::new(slot).passes.remove(0);
        feature.color_format = Some(texture.format());
        feature.reads.push(source.resource());
        if let Some(copy) = companion {
            Self::write_device_depth(&mut pass, &mut feature, views, copy)?;
        }
        Ok((pass, feature))
    }

    /// Adds a device depth copy to a depth snapshot pass as its second colour attachment, named
    /// `name` in the frame's plan.
    fn write_device_depth(
        pass: &mut PassDeclaration,
        feature: &mut worldrunner_render_post::FeaturePass,
        views: &mut Vec<AttachmentView>,
        copy: DeviceDepthCopy<'_>,
    ) -> Result<(), FrameError> {
        let DeviceDepthCopy { name, held } = copy;
        let device_depth = held.as_ref().ok_or(FrameError::UnsupportedEffect(
            "the device depth snapshot is not allocated",
        ))?;
        let resource = ResourceRef::new(name);
        let view = AttachmentView::new(resource, &device_depth.texture)?;
        pass.additional_colors
            .push(crate::compositor::attachment(resource, &view, false));
        feature
            .additional_color_formats
            .push(device_depth.texture.format());
        views.push(view);
        Ok(())
    }
}
fn entry(binding: u32, depth: bool, samples: u32) -> wgpu::BindGroupLayoutEntry {
    wgpu::BindGroupLayoutEntry {
        binding,
        visibility: wgpu::ShaderStages::FRAGMENT,
        ty: wgpu::BindingType::Texture {
            sample_type: if depth {
                wgpu::TextureSampleType::Depth
            } else {
                wgpu::TextureSampleType::Float { filterable: false }
            },
            view_dimension: wgpu::TextureViewDimension::D2,
            multisampled: samples > 1,
        },
        count: None,
    }
}

fn pipelines(
    device: &wgpu::Device,
    module: &wgpu::ShaderModule,
    samples: u32,
) -> (wgpu::RenderPipeline, wgpu::RenderPipeline) {
    let pipeline = |format, entry, depth| {
        let layout = source_layout(device, samples, depth);
        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("snapshots"),
            bind_group_layouts: &[Some(&layout)],
            immediate_size: 0,
        });
        device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("after opaque snapshot"),
            layout: Some(&pipeline_layout),
            vertex: wgpu::VertexState {
                module,
                entry_point: Some("vs_snapshot"),
                compilation_options: wgpu::PipelineCompilationOptions::default(),
                buffers: &[],
            },
            fragment: Some(wgpu::FragmentState {
                module,
                entry_point: Some(entry),
                compilation_options: wgpu::PipelineCompilationOptions::default(),
                targets: &[Some(wgpu::ColorTargetState {
                    format,
                    blend: None,
                    write_mask: wgpu::ColorWrites::ALL,
                })],
            }),
            primitive: wgpu::PrimitiveState::default(),
            depth_stencil: None,
            multisample: wgpu::MultisampleState::default(),
            multiview_mask: None,
            cache: None,
        })
    };

    (
        pipeline(wgpu::TextureFormat::Rgba16Float, "fs_color", false),
        pipeline(wgpu::TextureFormat::R32Float, "fs_depth", true),
    )
}

/// The depth snapshot pass that also writes the device depth, as its second colour attachment. It
/// shares the bind group layout of `linear`, so one source group serves both pipelines.
fn device_depth_pipeline(
    device: &wgpu::Device,
    module: &wgpu::ShaderModule,
    linear: &wgpu::RenderPipeline,
) -> wgpu::RenderPipeline {
    let layout = linear.get_bind_group_layout(0);
    let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
        label: Some("snapshots with device depth"),
        bind_group_layouts: &[Some(&layout)],
        immediate_size: 0,
    });
    let target = Some(wgpu::ColorTargetState {
        format: wgpu::TextureFormat::R32Float,
        blend: None,
        write_mask: wgpu::ColorWrites::ALL,
    });
    device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: Some("after opaque depth snapshot with device depth"),
        layout: Some(&pipeline_layout),
        vertex: wgpu::VertexState {
            module,
            entry_point: Some("vs_snapshot"),
            compilation_options: wgpu::PipelineCompilationOptions::default(),
            buffers: &[],
        },
        fragment: Some(wgpu::FragmentState {
            module,
            entry_point: Some("fs_depth_device"),
            compilation_options: wgpu::PipelineCompilationOptions::default(),
            targets: &[target.clone(), target],
        }),
        primitive: wgpu::PrimitiveState::default(),
        depth_stencil: None,
        multisample: wgpu::MultisampleState::default(),
        multiview_mask: None,
        cache: None,
    })
}

fn source_layout(device: &wgpu::Device, samples: u32, depth: bool) -> wgpu::BindGroupLayout {
    device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
        label: Some("snapshot source"),
        entries: &[
            wgpu::BindGroupLayoutEntry {
                binding: 0,
                visibility: wgpu::ShaderStages::FRAGMENT,
                ty: wgpu::BindingType::Buffer {
                    ty: wgpu::BufferBindingType::Uniform,
                    has_dynamic_offset: false,
                    min_binding_size: None,
                },
                count: None,
            },
            entry(if depth { 2 } else { 1 }, depth, samples),
        ],
    })
}

fn snapshot_source(samples: u32) -> String {
    include_str!("snapshot.wgsl")
        .anchored(
            "water::snapshots::snapshot_source",
            1,
            "SOURCE_COLOR",
            if samples == 1 {
                "texture_2d<f32>"
            } else {
                "texture_multisampled_2d<f32>"
            },
        )
        .anchored(
            "water::snapshots::snapshot_source",
            1,
            "SOURCE_DEPTH",
            if samples == 1 {
                "texture_depth_2d"
            } else {
                "texture_depth_multisampled_2d"
            },
        )
        .anchored(
            "water::snapshots::snapshot_source",
            3,
            "SAMPLE_COUNT",
            &samples.to_string(),
        )
        .anchored(
            "water::snapshots::snapshot_source",
            1,
            "DEPTH_LOAD",
            if samples == 1 {
                "textureLoad(source_depth, pixel, 0)"
            } else {
                "textureLoad(source_depth, pixel, sample_index)"
            },
        )
        .anchored(
            "water::snapshots::snapshot_source",
            1,
            "COLOR_LOAD",
            if samples == 1 {
                "textureLoad(source_color, pixel, 0)"
            } else {
                "textureLoad(source_color, pixel, sample_index)"
            },
        )
}
