use super::*;
use crate::compositor::game::GameBuffer;

#[test]
fn declared_buffer_write_is_visible_after_its_frame_submits() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = crate::device::GpuContext::shared_for_test().unwrap();
    let resources = GameResources::for_context(&context);
    let buffer = resources
        .declare_buffer(&GameBufferDeclaration {
            label: "frame-written bytes",
            usage: GameBufferUsage::Uniform,
            contents: &[4, 3, 2, 1],
        })
        .unwrap();
    assert_eq!(&resources.read_buffer(buffer).unwrap()[..4], &[4, 3, 2, 1]);
    context
        .submission()
        .prepare(context.device(), |encoder, _| {
            let mut prepare =
                worldrunner_render_post::PrepareContext::new(context.device(), encoder)?;
            resources
                .write(&mut prepare, buffer, 0, &[8, 7, 6, 5])
                .unwrap();
            prepare.finish();
            Ok::<_, worldrunner_render_post::FrameError>(())
        })
        .unwrap()
        .submit()
        .unwrap()
        .index()
        .unwrap();
    assert_eq!(&resources.read_buffer(buffer).unwrap()[..4], &[8, 7, 6, 5]);
}

#[test]
fn a_rendered_game_pass_uses_a_declared_buffer_and_texture_before_and_after_write() {
    use worldrunner_render_program::runtime::ImportedResource;

    let _session = crate::test_support::SceneTestSession::acquire();
    let context = crate::device::GpuContext::shared_for_test().unwrap();
    let resources = GameResources::for_context(&context);
    let buffer_handle = resources
        .declare_buffer(&GameBufferDeclaration {
            label: "pass value",
            usage: GameBufferUsage::Uniform,
            contents: &1.0_f32.to_le_bytes(),
        })
        .unwrap();
    let texels = [128, 0, 0, 255];
    let texture_handle = resources
        .declare_texture(&GameTextureDeclaration {
            label: "pass colour",
            format: wgpu::TextureFormat::Rgba8Unorm,
            size: [1, 1, 1],
            dimension: wgpu::TextureViewDimension::D2,
            mip_levels: 1,
            texels: Some(&texels),
        })
        .unwrap();
    let ImportedResource::Buffer(buffer) = resources
        .import_buffer(
            worldrunner_render_program::binding::EngineSemantic::named("pass value"),
            buffer_handle,
        )
        .unwrap()
        .resource
    else {
        unreachable!();
    };
    let ImportedResource::Texture(texture) = resources
        .import_texture(
            worldrunner_render_program::binding::EngineSemantic::named("pass colour"),
            texture_handle,
        )
        .unwrap()
        .resource
    else {
        unreachable!();
    };
    let device = context.device();
    let layout = resource_layout(device);
    let group = resource_group(device, &layout, &buffer, &texture.view);
    let pipeline = resource_pipeline(device, &layout);
    let mut output = PixelTarget::new(device);
    let probe = RenderProbe {
        context: &context,
        pipeline: &pipeline,
        group: &group,
        buffer: buffer_handle,
        resources: &resources,
    };
    let before = probe.draw(&mut output, false);
    assert_eq!(&before[..3], &[128, 0, 0]);
    let after = probe.draw(&mut output, true);
    assert_eq!(&after[..3], &[32, 0, 0]);
}

fn resource_layout(device: &wgpu::Device) -> wgpu::BindGroupLayout {
    device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
        label: Some("declared game resources"),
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
            wgpu::BindGroupLayoutEntry {
                binding: 1,
                visibility: wgpu::ShaderStages::FRAGMENT,
                ty: wgpu::BindingType::Texture {
                    sample_type: wgpu::TextureSampleType::Float { filterable: false },
                    view_dimension: wgpu::TextureViewDimension::D2,
                    multisampled: false,
                },
                count: None,
            },
        ],
    })
}

fn resource_group(
    device: &wgpu::Device,
    layout: &wgpu::BindGroupLayout,
    buffer: &wgpu::Buffer,
    texture: &wgpu::TextureView,
) -> wgpu::BindGroup {
    device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("declared game resources"),
        layout,
        entries: &[
            wgpu::BindGroupEntry {
                binding: 0,
                resource: buffer.as_entire_binding(),
            },
            wgpu::BindGroupEntry {
                binding: 1,
                resource: wgpu::BindingResource::TextureView(texture),
            },
        ],
    })
}

fn resource_pipeline(
    device: &wgpu::Device,
    layout: &wgpu::BindGroupLayout,
) -> wgpu::RenderPipeline {
    let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: Some("declared resource pass"),
        source: wgpu::ShaderSource::Wgsl(
            "@group(0) @binding(0) var<uniform> value: f32;\n@group(0) @binding(1) var colour: texture_2d<f32>;\n@vertex fn vs(@builtin(vertex_index) i: u32) -> @builtin(position) vec4<f32> { let p = array<vec2<f32>, 3>(vec2<f32>(-1.0, -1.0), vec2<f32>(3.0, -1.0), vec2<f32>(-1.0, 3.0)); return vec4<f32>(p[i], 0.0, 1.0); }\n@fragment fn fs() -> @location(0) vec4<f32> { return textureLoad(colour, vec2<i32>(0), 0) * value; }".into(),
        ),
    });
    let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
        label: Some("declared resource pass"),
        bind_group_layouts: &[Some(layout)],
        immediate_size: 0,
    });
    device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: Some("declared resource pass"),
        layout: Some(&pipeline_layout),
        vertex: wgpu::VertexState {
            module: &shader,
            entry_point: Some("vs"),
            buffers: &[],
            compilation_options: wgpu::PipelineCompilationOptions::default(),
        },
        fragment: Some(wgpu::FragmentState {
            module: &shader,
            entry_point: Some("fs"),
            targets: &[Some(wgpu::ColorTargetState {
                format: wgpu::TextureFormat::Rgba8Unorm,
                blend: None,
                write_mask: wgpu::ColorWrites::ALL,
            })],
            compilation_options: wgpu::PipelineCompilationOptions::default(),
        }),
        primitive: wgpu::PrimitiveState::default(),
        depth_stencil: None,
        multisample: wgpu::MultisampleState::default(),
        multiview_mask: None,
        cache: None,
    })
}

fn pixel_target(device: &wgpu::Device) -> wgpu::Texture {
    device.create_texture(&wgpu::TextureDescriptor {
        label: Some("game pass output"),
        size: wgpu::Extent3d {
            width: 1,
            height: 1,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::Rgba8Unorm,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
        view_formats: &[],
    })
}

struct PixelTarget {
    texture: wgpu::Texture,
    view: wgpu::TextureView,
    readback: worldrunner_render_post::Readback,
}

impl PixelTarget {
    fn new(device: &wgpu::Device) -> Self {
        let texture = pixel_target(device);
        let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
        let readback = worldrunner_render_post::Readback::new(
            device,
            &worldrunner_render_gpu::census::MemoryCensus::new(),
            worldrunner_render_post::FrameConfig::new([1, 1], wgpu::TextureFormat::Rgba8Unorm, 1),
            1 << 20,
        )
        .unwrap();
        Self {
            texture,
            view,
            readback,
        }
    }
}

struct RenderProbe<'a> {
    context: &'a crate::device::GpuContext,
    pipeline: &'a wgpu::RenderPipeline,
    group: &'a wgpu::BindGroup,
    buffer: GameBuffer,
    resources: &'a GameResources,
}

impl RenderProbe<'_> {
    fn draw(&self, target: &mut PixelTarget, write: bool) -> Vec<u8> {
        let device = self.context.device();
        self.context
            .submission()
            .prepare(device, |encoder, _| {
                if write {
                    let mut prepare =
                        worldrunner_render_post::PrepareContext::new(device, encoder)?;
                    self.resources
                        .write(&mut prepare, self.buffer, 0, &0.25_f32.to_le_bytes())
                        .unwrap();
                    prepare.finish();
                }
                let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                    label: Some("game resource pass"),
                    color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                        view: &target.view,
                        depth_slice: None,
                        resolve_target: None,
                        ops: wgpu::Operations {
                            load: wgpu::LoadOp::Clear(wgpu::Color::BLACK),
                            store: wgpu::StoreOp::Store,
                        },
                    })],
                    ..Default::default()
                });
                pass.set_pipeline(self.pipeline);
                pass.set_bind_group(0, self.group, &[]);
                pass.draw(0..3, 0..1);
                drop(pass);
                Ok::<_, worldrunner_render_post::FrameError>(())
            })
            .unwrap()
            .submit()
            .unwrap()
            .index()
            .unwrap();
        target
            .readback
            .read(device, self.context.submission(), &target.texture)
            .unwrap()
    }
}

#[test]
fn resolved_upload_staging_chunk_is_reused_by_the_same_authority() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = pollster::block_on(crate::device::GpuContext::request_for_test()).unwrap();
    let resources = GameResources::for_context(&context);
    let buffer = resources
        .declare_buffer(&GameBufferDeclaration {
            label: "staging reuse probe",
            usage: GameBufferUsage::Uniform,
            contents: &[0; 4],
        })
        .unwrap();
    upload(&context, &resources, buffer, [9, 8, 7, 6]);
    context.submission().wait_submitted().unwrap();
    context
        .device()
        .poll(wgpu::PollType::wait_indefinitely())
        .unwrap();
    let census = context.submission().census().clone();
    let first = staging_bytes(&census);
    assert_eq!(first, 256 * 1024, "the first write creates one chunk");

    upload(&context, &resources, buffer, [1, 2, 3, 4]);
    assert_eq!(
        staging_bytes(&census),
        first,
        "the resolved chunk is reused without increasing staging bytes"
    );
}

fn upload(
    context: &crate::device::GpuContext,
    resources: &GameResources,
    buffer: GameBuffer,
    bytes: [u8; 4],
) {
    context
        .submission()
        .prepare(context.device(), |encoder, _| {
            let mut prepare =
                worldrunner_render_post::PrepareContext::new(context.device(), encoder)?;
            resources.write(&mut prepare, buffer, 0, &bytes).unwrap();
            prepare.finish();
            Ok::<_, worldrunner_render_post::FrameError>(())
        })
        .unwrap()
        .submit()
        .unwrap()
        .index()
        .unwrap();
}

fn staging_bytes(census: &worldrunner_render_gpu::census::MemoryCensus) -> u64 {
    census
        .snapshot()
        .owners()
        .iter()
        .filter(|(owner, _)| owner == "frame upload staging")
        .map(|(_, bytes)| *bytes)
        .sum()
}
#[test]
fn resolved_write_upload_staging_owner_leaves_the_census_with_its_authority() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = pollster::block_on(crate::device::GpuContext::request_for_test()).unwrap();
    let resources = GameResources::for_context(&context);
    let buffer = resources
        .declare_buffer(&GameBufferDeclaration {
            label: "released upload probe",
            usage: GameBufferUsage::Uniform,
            contents: &[0; 4],
        })
        .unwrap();
    let census = context.submission().census().clone();
    let staging_owner_bytes = || {
        census
            .snapshot()
            .owners()
            .iter()
            .filter(|(owner, _)| owner == "frame upload staging")
            .map(|(_, bytes)| *bytes)
            .sum::<u64>()
    };
    context
        .submission()
        .prepare(context.device(), |encoder, _| {
            let mut prepare =
                worldrunner_render_post::PrepareContext::new(context.device(), encoder)?;
            resources
                .write(&mut prepare, buffer, 0, &[9, 8, 7, 6])
                .unwrap();
            prepare.finish();
            Ok::<_, worldrunner_render_post::FrameError>(())
        })
        .unwrap()
        .submit()
        .unwrap()
        .index()
        .unwrap();
    context.submission().wait_submitted().unwrap();
    context
        .device()
        .poll(wgpu::PollType::wait_indefinitely())
        .unwrap();
    assert!(
        staging_owner_bytes() > 0,
        "the write owns an upload staging chunk"
    );
    drop((resources, context));
    assert_eq!(staging_owner_bytes(), 0, "the resolved owner is released");
}
