//! Sampler state: wrap and filter modes from a texture input or the texture itself.

use worldrunner_render_program::ids::{CameraId, MaterialId, RendererId, ShaderId, TextureId};
use worldrunner_render_program::layers::TextureInput;
use worldrunner_render_program::sampler::{Filter, SamplerCache, SamplerState, Wrap};
use worldrunner_render_program::unity::offscreen::FeedbackLoopDraws;
use worldrunner_render_program::unity::offscreen::frame::OffscreenFrame;
use worldrunner_render_program::unity::shader::{PassSelector, ProgramShader};
use worldrunner_render_program::unity::synthetic::shaders::{
    ALBEDO as ALBEDO_WGSL, albedo_parameters, no_cull, variant,
};
use worldrunner_render_program::unity::synthetic::{PassSpec, shader};

use super::camera::fixture;
use super::rig::{BLUE, Rig, layer, pixel, source, texture};

const TARGET: TextureId = TextureId(10);
const ALBEDO: TextureId = TextureId(7);
const RED: [u8; 4] = [255, 0, 0, 255];
const GREEN: [u8; 4] = [0, 255, 0, 255];
const WHITE: [u8; 4] = [255; 4];

fn gamma() -> PassSelector {
    PassSelector::Tag {
        key: "LightMode".to_owned(),
        values: vec!["Gamma".to_owned()],
    }
}

fn point(wrap: Wrap) -> SamplerState {
    SamplerState::new(wrap, wrap, Filter::Point)
}

/// A 4x1 target covered by one renderer that samples a 4x1 albedo texture (red, green, blue,
/// white), half a texture to the right of each fragment. With uv at the pixel centers 1/8, 3/8,
/// 5/8 and 7/8 the shifted coordinates are 5/8, 7/8, 9/8 and 11/8. Point sampling reads texel
/// floor(4u): blue and white inside the texture, and past its edge
/// - clamp: white, white
/// - repeat: 1/8 and 3/8 give red and green
/// - mirror: 7/8 and 5/8 give white and blue.
pub fn shifted(rig: &mut Rig, sampler: Option<SamplerState>) -> OffscreenFrame {
    let mut frame = fixture(rig, 1 << 1);
    frame.render_textures = vec![texture(10, [4, 1])];
    frame.cameras.get_mut(&CameraId(1)).unwrap().pass = gamma();
    frame.renderers.get_mut(&RendererId(1)).unwrap().per_draw =
        std::sync::Arc::new(layer(&[("_Place", [1.0, 1.0, 0.0, 0.0])]));
    let mut albedo = source(7, [4, 1], [RED, GREEN, BLUE, WHITE].concat());
    albedo.sampler = sampler;
    rig.state.set_texture(&mut rig.runtime, &albedo).unwrap();
    frame
        .materials
        .get_mut(&MaterialId(1))
        .unwrap()
        .properties
        .textures
        .insert(
            "_Albedo".to_owned(),
            TextureInput {
                texture: ALBEDO,
                sampler: None,
            },
        );
    frame
        .materials
        .get_mut(&MaterialId(1))
        .unwrap()
        .properties
        .values = layer(&[("_Tint", [1.0; 4])]).values;
    frame
}

fn row(rig: &mut Rig, frame: &OffscreenFrame) -> Vec<[u8; 4]> {
    let image = rig.run(frame, &[(TARGET, 0, 0)]).unwrap().remove(0);
    (0..4).map(|x| pixel(&image, 4, (x, 0))).collect()
}

#[test]
fn a_texture_without_a_state_keeps_the_fixed_sampler_that_clamps_to_the_edge() {
    let mut rig = Rig::new();
    let frame = shifted(&mut rig, None);
    let row = row(&mut rig, &frame);
    // 9/8 and 11/8 are past the right edge, where clamping reads the last texel. The filter is
    // linear, so only the pixels that read the last texel alone are exact.
    assert_eq!(row[2], WHITE);
    assert_eq!(row[3], WHITE);
}

#[test]
fn a_texture_with_a_repeat_state_wraps_the_coordinate() {
    let mut rig = Rig::new();
    let frame = shifted(&mut rig, Some(point(Wrap::Repeat)));
    assert_eq!(row(&mut rig, &frame), [BLUE, WHITE, RED, GREEN]);
}

#[test]
fn a_texture_with_a_clamp_state_reads_the_edge_texel_past_the_edge() {
    let mut rig = Rig::new();
    let frame = shifted(&mut rig, Some(point(Wrap::Clamp)));
    assert_eq!(row(&mut rig, &frame), [BLUE, WHITE, WHITE, WHITE]);
}

#[test]
fn an_inline_point_repeat_sampler_overrides_the_texture_clamp() {
    let mut rig = Rig::new();
    let mut frame = shifted(&mut rig, Some(point(Wrap::Clamp)));
    let wgsl = ALBEDO_WGSL.replace("albedo_sampler", "sampler_PointRepeat");
    let synthetic = no_cull(shader(
        &[],
        &[PassSpec {
            tags: vec![("LIGHTMODE", "Gamma")],
            variants: vec![variant(&[], &wgsl, "fs_shifted", albedo_parameters())],
        }],
    ));
    let shader = ShaderId(2);
    rig.state.add_shader(
        shader,
        ProgramShader::new(synthetic.shader, synthetic.chunks).unwrap(),
    );
    frame.materials.get_mut(&MaterialId(1)).unwrap().shader = Some(shader);
    assert_eq!(row(&mut rig, &frame), [BLUE, WHITE, RED, GREEN]);
}

#[test]
fn a_mirror_state_reflects_the_coordinate() {
    let mut rig = Rig::new();
    let frame = shifted(&mut rig, Some(point(Wrap::Mirror)));
    assert_eq!(row(&mut rig, &frame), [BLUE, WHITE, WHITE, BLUE]);
}

#[test]
fn the_state_of_a_texture_input_overrides_the_state_of_the_texture() {
    let mut rig = Rig::new();
    let mut frame = shifted(&mut rig, Some(point(Wrap::Clamp)));
    frame
        .materials
        .get_mut(&MaterialId(1))
        .unwrap()
        .properties
        .textures
        .get_mut("_Albedo")
        .unwrap()
        .sampler = Some(point(Wrap::Repeat));
    assert_eq!(row(&mut rig, &frame), [BLUE, WHITE, RED, GREEN]);
}

#[test]
fn a_texture_a_higher_layer_names_replaces_the_one_below() {
    let mut rig = Rig::new();
    let mut frame = shifted(&mut rig, Some(point(Wrap::Repeat)));
    rig.state
        .set_texture(
            &mut rig.runtime,
            &source(8, [2, 1], [GREEN, GREEN].concat()),
        )
        .unwrap();
    std::sync::Arc::make_mut(&mut frame.renderers.get_mut(&RendererId(1)).unwrap().block)
        .textures
        .insert(
            "_Albedo".to_owned(),
            TextureInput {
                texture: TextureId(8),
                sampler: None,
            },
        );
    assert_eq!(row(&mut rig, &frame), [GREEN; 4]);
}

#[test]
fn a_draw_that_samples_the_texture_it_renders_into_is_left_out_before_the_executor() {
    let mut rig = Rig::new();
    let mut frame = shifted(&mut rig, None);
    frame
        .materials
        .get_mut(&MaterialId(1))
        .unwrap()
        .properties
        .textures
        .insert(
            "_Albedo".to_owned(),
            TextureInput {
                texture: TARGET,
                sampler: None,
            },
        );
    let operations = rig.build(&frame).unwrap();
    assert_eq!(
        operations.feedback_loop_draws(),
        vec![FeedbackLoopDraws {
            texture: TARGET,
            draws: 1
        }]
    );
    // The planner left the draw out, so the contract's hazard check has nothing to refuse.
    let encoder = rig.gpu.authority.begin(&rig.gpu.device).unwrap();
    let admitted = operations.admit(&encoder).unwrap();
    encoder.finish().cancel();
    drop(admitted);
}

fn trilinear(wrap_w: Wrap, anisotropy: u16) -> SamplerState {
    SamplerState {
        wrap_w,
        anisotropy,
        ..SamplerState::new(Wrap::Repeat, Wrap::Repeat, Filter::Trilinear)
    }
}

#[test]
fn states_that_differ_only_in_anisotropy_or_wrap_w_get_samplers_of_their_own() {
    let rig = Rig::new();
    let mut cache = SamplerCache::new(&rig.gpu.device);
    let base = trilinear(Wrap::Clamp, 1);
    for state in [base, trilinear(Wrap::Clamp, 8), trilinear(Wrap::Repeat, 1)] {
        let _sampler = cache.get(Some(state));
    }
    assert_eq!(cache.states(), 3);
    let _again = cache.get(Some(trilinear(Wrap::Clamp, 8)));
    assert_eq!(cache.states(), 3);
    let _compared = cache.comparison(trilinear(Wrap::Clamp, 8), wgpu::CompareFunction::Less);
    let _other = cache.comparison(trilinear(Wrap::Clamp, 16), wgpu::CompareFunction::Less);
    assert_eq!(cache.comparisons(), 2);
}

/// Pixels 0 and 1 read the two-slice volume past w = 1. Pixel 2 reads the mip chain with a
/// footprint sixteen texels wide and one texel high.
const PROBE_WGSL: &str = "
@group(0) @binding(0) var volume: texture_3d<f32>;
@group(0) @binding(1) var mips: texture_2d<f32>;
@group(0) @binding(2) var probe: sampler;
@vertex fn vs(@builtin(vertex_index) i: u32) -> @builtin(position) vec4<f32> {
    return vec4(f32((i << 1u) & 2u) * 2.0 - 1.0, f32(i & 2u) * 2.0 - 1.0, 0.0, 1.0);
}
@fragment fn fs(@builtin(position) p: vec4<f32>) -> @location(0) vec4<f32> {
    let w = select(1.25, 1.75, p.x > 1.0);
    let slice = textureSampleLevel(volume, probe, vec3(0.5, 0.5, w), 0.0);
    let dx = vec2(2.0, 0.0);
    let dy = vec2(0.0, 0.125);
    let chain = textureSampleGrad(mips, probe, vec2(0.5), dx, dy);
    if p.x > 2.0 { return chain; }
    return slice;
}";

/// A texture whose mip `level` holds `texels`, repeated over the mip.
fn probe_texture(
    rig: &Rig,
    dimension: wgpu::TextureDimension,
    size: wgpu::Extent3d,
    mips: &[&[[u8; 4]]],
) -> wgpu::TextureView {
    let texture = rig.gpu.device.create_texture(&wgpu::TextureDescriptor {
        label: Some("sampler probe"),
        size,
        mip_level_count: u32::try_from(mips.len()).unwrap(),
        sample_count: 1,
        dimension,
        format: wgpu::TextureFormat::Rgba8Unorm,
        usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
        view_formats: &[],
    });
    for (level, texels) in (0_u32..).zip(mips) {
        let extent = size.mip_level_size(level, dimension);
        let count = extent.width * extent.height * extent.depth_or_array_layers;
        let bytes: Vec<u8> = (0..count as usize)
            .flat_map(|i| texels[i % texels.len()])
            .collect();
        let mut target = texture.as_image_copy();
        target.mip_level = level;
        let layout = wgpu::TexelCopyBufferLayout {
            offset: 0,
            bytes_per_row: Some(extent.width * 4),
            rows_per_image: Some(extent.height),
        };
        rig.gpu
            .authority
            .write_texture(target, &bytes, layout, extent);
    }
    texture.create_view(&wgpu::TextureViewDescriptor::default())
}

fn probe_pipeline(device: &wgpu::Device) -> wgpu::RenderPipeline {
    let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: Some("sampler probe"),
        source: wgpu::ShaderSource::Wgsl(PROBE_WGSL.into()),
    });
    device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: Some("sampler probe"),
        layout: None,
        vertex: wgpu::VertexState {
            module: &module,
            entry_point: Some("vs"),
            compilation_options: wgpu::PipelineCompilationOptions::default(),
            buffers: &[],
        },
        fragment: Some(wgpu::FragmentState {
            module: &module,
            entry_point: Some("fs"),
            compilation_options: wgpu::PipelineCompilationOptions::default(),
            targets: &[Some(wgpu::TextureFormat::Rgba8Unorm.into())],
        }),
        primitive: wgpu::PrimitiveState::default(),
        depth_stencil: None,
        multisample: wgpu::MultisampleState::default(),
        multiview_mask: None,
        cache: None,
    })
}

/// Draws the three probe pixels through `state`'s sampler and returns their bytes.
fn probe(rig: &Rig, state: SamplerState) -> Vec<u8> {
    let device = &rig.gpu.device;
    let extent = |width, depth_or_array_layers| wgpu::Extent3d {
        width,
        height: width,
        depth_or_array_layers,
    };
    let volume = probe_texture(
        rig,
        wgpu::TextureDimension::D3,
        extent(1, 2),
        &[&[RED, GREEN]],
    );
    let levels: [&[[u8; 4]]; 4] = [&[RED], &[RED], &[RED], &[GREEN]];
    let mips = probe_texture(rig, wgpu::TextureDimension::D2, extent(8, 1), &levels);
    let pipeline = probe_pipeline(device);
    let sampler = SamplerCache::new(device).get(Some(state));
    let group = device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("sampler probe"),
        layout: &pipeline.get_bind_group_layout(0),
        entries: &[
            wgpu::BindGroupEntry {
                binding: 0,
                resource: wgpu::BindingResource::TextureView(&volume),
            },
            wgpu::BindGroupEntry {
                binding: 1,
                resource: wgpu::BindingResource::TextureView(&mips),
            },
            wgpu::BindGroupEntry {
                binding: 2,
                resource: wgpu::BindingResource::Sampler(sampler.sampler()),
            },
        ],
    });
    draw_probe(rig, &pipeline, &group)
}

fn draw_probe(rig: &Rig, pipeline: &wgpu::RenderPipeline, group: &wgpu::BindGroup) -> Vec<u8> {
    let device = &rig.gpu.device;
    let format = wgpu::TextureFormat::Rgba8Unorm;
    let target = worldrunner_render_post::color_texture(device, "sampler probe", [3, 1], format);
    let view = target.create_view(&wgpu::TextureViewDescriptor::default());
    let mut encoder = rig.gpu.authority.begin(device).unwrap();
    {
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("sampler probe"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: &view,
                resolve_target: None,
                depth_slice: None,
                ops: wgpu::Operations {
                    load: wgpu::LoadOp::Clear(wgpu::Color::BLACK),
                    store: wgpu::StoreOp::Store,
                },
            })],
            ..Default::default()
        });
        pass.set_pipeline(pipeline);
        pass.set_bind_group(0, group, &[]);
        pass.draw(0..3, 0..1);
    }
    encoder.finish().submit().unwrap().index().unwrap();
    let config = worldrunner_render_post::FrameConfig::new([3, 1], format, 1);
    worldrunner_render_post::Readback::new(
        device,
        &worldrunner_render_gpu::census::MemoryCensus::new(),
        config,
        1 << 16,
    )
    .unwrap()
    .read(device, &rig.gpu.authority, &target)
    .unwrap()
}

#[test]
fn a_sampler_built_with_new_reads_isotropically_and_clamps_along_w() {
    let rig = Rig::new();
    let state = SamplerState::new(Wrap::Mirror, Wrap::Repeat, Filter::Trilinear);
    // Past w = 1 a clamp reads the last slice. An isotropic read takes the mip of the long
    // axis, the smallest one.
    assert_eq!(probe(&rig, state), [GREEN, GREEN, GREEN].concat());
}

#[test]
fn a_trilinear_sampler_with_anisotropy_sixteen_is_made_on_a_device_without_a_validation_error() {
    let rig = Rig::new();
    let device = &rig.gpu.device;
    let scope = device.push_error_scope(wgpu::ErrorFilter::Validation);
    let mut cache = SamplerCache::new(device);
    let states = [
        trilinear(Wrap::Mirror, 16),
        SamplerState {
            anisotropy: 16,
            ..SamplerState::new(Wrap::Repeat, Wrap::Repeat, Filter::Point)
        },
        SamplerState {
            anisotropy: 16,
            ..SamplerState::new(Wrap::Repeat, Wrap::Repeat, Filter::Bilinear)
        },
        trilinear(Wrap::Repeat, u16::MAX),
    ];
    let kinds: Vec<_> = states
        .iter()
        .map(|&state| cache.get(Some(state)).kind())
        .collect();
    let compared = cache.comparison(trilinear(Wrap::Clamp, 16), wgpu::CompareFunction::LessEqual);
    let error = pollster::block_on(scope.pop()).map(|error| error.to_string());
    assert_eq!(error, None);
    assert_eq!(kinds[0], wgpu::SamplerBindingType::Filtering);
    assert_eq!(kinds[1], wgpu::SamplerBindingType::NonFiltering);
    assert_eq!(compared.kind(), wgpu::SamplerBindingType::Comparison);
}

#[test]
fn draws_sharing_a_texture_keep_distinct_sampler_overrides() {
    let mut retained = Rig::new();
    let mut frame = two_sampling_records(&mut retained);
    let first = read_sampling_records(&mut retained, &frame);
    assert_eq!(
        first,
        [[BLUE, WHITE, WHITE, WHITE], [BLUE, WHITE, RED, GREEN]]
    );
    frame
        .materials
        .get_mut(&MaterialId(2))
        .unwrap()
        .properties
        .textures
        .get_mut("_Albedo")
        .unwrap()
        .sampler = Some(point(Wrap::Mirror));
    let changed = read_sampling_records(&mut retained, &frame);
    assert_eq!(
        changed,
        [[BLUE, WHITE, WHITE, WHITE], [BLUE, WHITE, WHITE, BLUE]]
    );
    let mut cold = Rig::new();
    two_sampling_records(&mut cold);
    assert_eq!(changed, read_sampling_records(&mut cold, &frame));
}

const SAMPLER_TARGET: TextureId = TextureId(12);

fn two_sampling_records(rig: &mut Rig) -> OffscreenFrame {
    use worldrunner_render_program::unity::offscreen::frame::Record;

    let mut frame = shifted(rig, Some(point(Wrap::Clamp)));
    let mut second = frame.cameras[&CameraId(1)].clone();
    second.culling_mask = 1 << 2;
    frame.cameras.insert(CameraId(2), second);
    frame
        .render_textures
        .push(texture(SAMPLER_TARGET.0, [4, 1]));
    frame.records.push(Record::CameraRender {
        camera: CameraId(2),
        target: SAMPLER_TARGET,
    });
    let mut repeat = frame.materials[&MaterialId(1)].clone();
    repeat
        .properties
        .textures
        .get_mut("_Albedo")
        .unwrap()
        .sampler = Some(point(Wrap::Repeat));
    frame.materials.insert(MaterialId(2), repeat);
    frame.renderers.get_mut(&RendererId(2)).unwrap().per_draw =
        std::sync::Arc::new(layer(&[("_Place", [1.0, 1.0, 0.0, 0.0])]));
    frame
}

fn read_sampling_records(rig: &mut Rig, frame: &OffscreenFrame) -> Vec<[[u8; 4]; 4]> {
    rig.run(frame, &[(TARGET, 0, 0), (SAMPLER_TARGET, 0, 0)])
        .unwrap()
        .iter()
        .map(|image| [0, 1, 2, 3].map(|x| pixel(image, 4, (x, 0))))
        .collect()
}
