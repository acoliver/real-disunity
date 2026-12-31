//! GPU filtering contract for device-depth bindings.
use super::common;
use worldrunner_render_gpu::configuration::AllocationBudget;
use worldrunner_render_scene::{device::GpuContext, wgpu};

fn context() -> GpuContext {
    GpuContext::shared_for_test_with_features(wgpu::Features::empty()).expect("a test GPU")
}

struct DepthRig {
    context: GpuContext,
    device: wgpu::Device,
    runtime: worldrunner_render_program::runtime::ProgramRuntime,
    program: worldrunner_render_program::runtime::GraphicsProgram,
    texture: wgpu::Texture,
    sampler: wgpu::Sampler,
    target: wgpu::Texture,
    state: worldrunner_render_program::state::RenderState,
    signature: worldrunner_render_program::runtime::TargetSignature,
}

/// A 4x1 single-mip texture.
fn strip(
    device: &wgpu::Device,
    label: &str,
    format: wgpu::TextureFormat,
    usage: wgpu::TextureUsages,
) -> wgpu::Texture {
    device.create_texture(&wgpu::TextureDescriptor {
        label: Some(label),
        size: wgpu::Extent3d {
            width: 4,
            height: 1,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format,
        usage,
        view_formats: &[],
    })
}

fn opaque_state() -> worldrunner_render_program::state::RenderState {
    worldrunner_render_program::state::RenderState {
        raster: worldrunner_render_program::state::RasterState {
            cull: None,
            front_face: wgpu::FrontFace::Ccw,
            alpha_to_coverage: false,
        },
        colors: vec![Some(worldrunner_render_program::state::ColorState {
            blend: None,
            write_mask: wgpu::ColorWrites::ALL,
        })],
        depth: None,
        stencil: None,
    }
}

fn depth_rig() -> DepthRig {
    let context = context();
    let device = context.device().clone();
    let texture = strip(
        &device,
        "device depth ramp",
        wgpu::TextureFormat::R32Float,
        wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
    );
    upload_ramp(&context, &device, &texture);
    let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
        mag_filter: wgpu::FilterMode::Linear,
        min_filter: wgpu::FilterMode::Linear,
        address_mode_u: wgpu::AddressMode::ClampToEdge,
        address_mode_v: wgpu::AddressMode::ClampToEdge,
        ..Default::default()
    });
    let runtime = worldrunner_render_program::runtime::ProgramRuntime::new(
        device.clone(),
        context.submission().clone(),
        AllocationBudget(1 << 24),
    );
    let program = depth_program(&runtime);
    let target = strip(
        &device,
        "device depth sampled",
        wgpu::TextureFormat::Rgba8Unorm,
        wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
    );
    let signature = worldrunner_render_program::runtime::TargetSignature::new(
        &[wgpu::TextureFormat::Rgba8Unorm],
        None,
        1,
    )
    .unwrap();
    DepthRig {
        context,
        device,
        runtime,
        program,
        texture,
        sampler,
        target,
        state: opaque_state(),
        signature,
    }
}

fn upload_ramp(context: &GpuContext, device: &wgpu::Device, texture: &wgpu::Texture) {
    let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
    let staging = device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("device depth ramp staging"),
        size: u64::from(wgpu::COPY_BYTES_PER_ROW_ALIGNMENT),
        usage: wgpu::BufferUsages::COPY_SRC,
        mapped_at_creation: true,
    });
    if let Ok(mut range) = staging.get_mapped_range_mut(..) {
        range.slice(..16).copy_from_slice(
            &[0.0f32, 0.25, 0.75, 1.0]
                .into_iter()
                .flat_map(f32::to_le_bytes)
                .collect::<Vec<_>>(),
        );
    }
    staging.unmap();
    encoder.copy_buffer_to_texture(
        wgpu::TexelCopyBufferInfo {
            buffer: &staging,
            layout: wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(wgpu::COPY_BYTES_PER_ROW_ALIGNMENT),
                rows_per_image: Some(1),
            },
        },
        texture.as_image_copy(),
        wgpu::Extent3d {
            width: 4,
            height: 1,
            depth_or_array_layers: 1,
        },
    );
    context
        .submission()
        .submit_commands([encoder.finish()])
        .unwrap()
        .index()
        .unwrap();
}

fn depth_program(
    runtime: &worldrunner_render_program::runtime::ProgramRuntime,
) -> worldrunner_render_program::runtime::GraphicsProgram {
    let shader = "
@group(0) @binding(0) var depth: texture_2d<f32>;
@group(0) @binding(1) var sampled: sampler;
@vertex fn vs(@builtin(vertex_index) i: u32) -> @builtin(position) vec4<f32> {
    let corner = vec2<f32>(f32((i << 1u) & 2u), f32(i & 2u));
    return vec4<f32>(corner * 2.0 - 1.0, 0.0, 1.0);
}
@fragment fn fs(@builtin(position) p: vec4<f32>) -> @location(0) vec4<f32> {
    let value = textureSample(depth, sampled, vec2<f32>(0.375, 0.5)).r;
    return vec4<f32>(value, value, value, 1.0);
}
";
    common::graphics(
        runtime,
        shader,
        "vs",
        "fs",
        worldrunner_render_program::module::StageDeclarations::default(),
        worldrunner_render_program::module::StageDeclarations {
            resources: worldrunner_render_program::binding::ResourceLayout::new(vec![
                common::texture_binding(
                    0,
                    "device.depth",
                    wgpu::TextureSampleType::Float { filterable: true },
                ),
                worldrunner_render_program::binding::ResourceBinding {
                    at: worldrunner_render_program::binding::BindingAddress { set: 0, binding: 1 },
                    source: worldrunner_render_program::binding::BindingSource::Engine(
                        worldrunner_render_program::binding::EngineSemantic::named(
                            "device.sampler",
                        ),
                    ),
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    kind: worldrunner_render_program::binding::ResourceKind::Sampler(
                        wgpu::SamplerBindingType::Filtering,
                    ),
                },
            ]),
            constants: Vec::new(),
        },
    )
}

impl DepthRig {
    fn draw(&mut self) -> Result<worldrunner_render_program::runtime::PreparedProgramDraw, String> {
        let imports = vec![
            worldrunner_render_program::runtime::Import::texture(
                worldrunner_render_program::binding::EngineSemantic::named("device.depth"),
                self.texture.clone(),
                self.texture
                    .create_view(&wgpu::TextureViewDescriptor::default()),
            ),
            worldrunner_render_program::runtime::Import::sampler(
                worldrunner_render_program::binding::EngineSemantic::named("device.sampler"),
                self.sampler.clone(),
            ),
        ];
        self.runtime
            .prepare_imported_draw(
                &worldrunner_render_program::runtime::ImportedDraw {
                    program: &self.program,
                    state: &self.state,
                    vertex_inputs: &[],
                    bindings: &[],
                    imports: &imports,
                    sets: &[],
                    topology: wgpu::PrimitiveTopology::TriangleList,
                    geometry: &worldrunner_render_program::runtime::ImportedGeometry::Vertices {
                        first: 0,
                        count: 3,
                    },
                    instances: 0..1,
                    owners: &[],
                },
                self.signature,
            )
            .map_err(|error| format!("{error:?}"))
    }

    fn record_and_read(
        &mut self,
        draw: &worldrunner_render_program::runtime::PreparedProgramDraw,
    ) -> Vec<u8> {
        let mut encoder = self
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
        {
            let view = self
                .target
                .create_view(&wgpu::TextureViewDescriptor::default());
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("sample device depth"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &view,
                    depth_slice: None,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT),
                        store: wgpu::StoreOp::Store,
                    },
                })],
                depth_stencil_attachment: None,
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            });
            worldrunner_render_program::record::ProgramPass::new(&mut pass)
                .record(draw, &worldrunner_render_program::record::DrawOffsets::NONE);
        }
        self.context
            .submission()
            .submit_commands([encoder.finish()])
            .unwrap()
            .index()
            .unwrap();
        let mut readback = worldrunner_render_post::Readback::new(
            &self.device,
            self.context.submission().census(),
            worldrunner_render_post::FrameConfig::new([4, 1], wgpu::TextureFormat::Rgba8Unorm, 1),
            1 << 16,
        )
        .unwrap();
        readback
            .read(&self.device, self.context.submission(), &self.target)
            .unwrap()
    }
}

#[test]
fn device_depth_filters_only_when_enabled() {
    let _session = worldrunner_render_scene::test_support::SceneTestSession::acquire();
    assert!(
        worldrunner_render_scene::compositor::device_depth_filterable(
            wgpu::Features::FLOAT32_FILTERABLE
        )
    );
    assert!(
        !worldrunner_render_scene::compositor::device_depth_filterable(wgpu::Features::empty())
    );
    // A device-feature unit case independent of adapter support: the gate is pure, and a
    // device without the feature is asked for a filterable R32Float binding below.
    let mut rig = depth_rig();
    let device_enabled = rig
        .device
        .features()
        .contains(wgpu::Features::FLOAT32_FILTERABLE);
    let adapter_offers = rig
        .context
        .adapter()
        .features()
        .contains(wgpu::Features::FLOAT32_FILTERABLE);
    assert_eq!(
        device_enabled, adapter_offers,
        "the shared test device enables exactly what its adapter offers"
    );
    let draw = rig.draw();
    if device_enabled {
        let draw = draw.expect("a filterable R32Float depth binds when the feature is enabled");
        let bytes = rig.record_and_read(&draw);
        let reds: Vec<u8> = bytes.chunks_exact(4).map(|texel| texel[0]).collect();
        assert!(
            reds.iter().all(|red| *red == 64 || *red == 65),
            "the ramp samples at the midpoint 0.25: {reds:?}"
        );
    } else {
        let Err(error) = draw else {
            panic!("a filterable R32Float depth must be rejected with the feature disabled");
        };
        assert!(
            error.contains("WrongResource") || error.contains("float"),
            "rejection names the resource: {error}"
        );
    }
}
