use super::*;
use wgpu::{
    BlendComponent, BlendFactor, BlendOperation, BlendState, ColorTargetState, ColorWrites,
    FragmentState, MultisampleState, RenderPipeline, RenderPipelineDescriptor,
    ShaderModuleDescriptor, ShaderSource, VertexState,
};

const HALF_MAX: f32 = 65_504.0;
const EXPOSURE_MICRO: u16 = 10;

#[test]
fn additive_overflow_at_partial_msaa_coverage_is_capped_at_the_resolved_hdr_read() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = context();
    let mut parts = effect_parts();
    parts.grading.exposure_micro = u32::from(EXPOSURE_MICRO);
    let effects = SceneEffects::new(parts).unwrap();
    let renderer = FrameRenderer::hdr(
        &context,
        [TARGET; 2],
        COLOR_FORMAT,
        4,
        ToneMap::Reinhard,
        Some(&effects),
    )
    .unwrap();
    let probe = masked_additive_pipeline(context.device(), 1024.0);
    let covered = draw_layers(&context, &renderer, &probe, 1);
    assert!(
        (covered - 512.0).abs() <= f32::EPSILON,
        "coverage probe: {covered}"
    );
    let hot = masked_additive_pipeline(context.device(), HALF_MAX);
    let twice = draw_layers(&context, &renderer, &hot, 2);
    // Storage and resolve precision are adapter-dependent. The two covered samples
    // receive 2 * HALF_MAX before storage; the other two receive no draws.
    assert!(
        (HALF_MAX * 0.5..=HALF_MAX).contains(&twice) || twice == f32::INFINITY,
        "two layers: {twice}"
    );
    let exposed = twice.min(HALF_MAX) * (f32::from(EXPOSURE_MICRO) / 1_000_000.0);
    let output = read_hdr_output(&context, &renderer);
    let actual = pixel(&output, TARGET / 2, TARGET / 2);
    println!(
        "half-covered additive pixel: coverage probe {covered}, two layers {twice}, display {actual:?}"
    );
    expect_rgb(actual, [exposed / (1.0 + exposed), 0.0, 0.0]);
}

fn masked_additive_pipeline(device: &wgpu::Device, red: f32) -> RenderPipeline {
    let module = device.create_shader_module(ShaderModuleDescriptor {
        label: Some("half-covered additive overflow"),
        source: ShaderSource::Wgsl(
            r"
            override RED: f32;
            @vertex fn vs(@builtin(vertex_index) i: u32) -> @builtin(position) vec4<f32> {
                let corner = vec2<f32>(f32((i << 1u) & 2u), f32(i & 2u));
                return vec4<f32>(2.0 * corner - 1.0, 0.0, 1.0);
            }
            struct FragmentOutput {
                @location(0) color: vec4<f32>,
                @builtin(sample_mask) mask: u32,
            }
            @fragment fn fs() -> FragmentOutput {
                return FragmentOutput(vec4<f32>(RED, 0.0, 0.0, 1.0), 3u);
            }
            "
            .into(),
        ),
    });
    device.create_render_pipeline(&RenderPipelineDescriptor {
        label: Some("half-covered additive overflow"),
        layout: None,
        vertex: VertexState {
            module: &module,
            entry_point: Some("vs"),
            compilation_options: wgpu::PipelineCompilationOptions::default(),
            buffers: &[],
        },
        primitive: wgpu::PrimitiveState::default(),
        depth_stencil: None,
        multisample: MultisampleState {
            count: 4,
            ..Default::default()
        },
        fragment: Some(FragmentState {
            module: &module,
            entry_point: Some("fs"),
            compilation_options: wgpu::PipelineCompilationOptions {
                constants: &[("RED", f64::from(red))],
                ..wgpu::PipelineCompilationOptions::default()
            },
            targets: &[Some(ColorTargetState {
                format: SCENE_FORMAT,
                blend: Some(BlendState {
                    color: BlendComponent {
                        src_factor: BlendFactor::SrcAlpha,
                        dst_factor: BlendFactor::One,
                        operation: BlendOperation::Add,
                    },
                    alpha: BlendComponent {
                        src_factor: BlendFactor::Zero,
                        dst_factor: BlendFactor::One,
                        operation: BlendOperation::Add,
                    },
                }),
                write_mask: ColorWrites::ALL,
            })],
        }),
        multiview_mask: None,
        cache: None,
    })
}

fn draw_layers(
    context: &GpuContext,
    renderer: &FrameRenderer,
    pipeline: &RenderPipeline,
    layers: u32,
) -> f32 {
    let mut encoder = context.submission().begin(context.device()).unwrap();
    {
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: renderer.targets().scene(),
                resolve_target: None,
                depth_slice: None,
                ops: wgpu::Operations {
                    load: wgpu::LoadOp::Clear(wgpu::Color::BLACK),
                    store: wgpu::StoreOp::Store,
                },
            })],
            ..wgpu::RenderPassDescriptor::default()
        });
        pass.set_pipeline(pipeline);
        for _ in 0..layers {
            pass.draw(0..3, 0..1);
        }
    }
    renderer.encode_resolve(&mut encoder);
    encoder.finish().submit().unwrap();
    read_center(context, renderer.targets().texture())[0]
}
