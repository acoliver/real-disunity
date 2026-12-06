//! Reproject a GL-unprojected ray into the same camera's depth and color textures.

use glam::Quat;
use worldrunner_world_simulation::graphics::{WorldRenderTexture, WorldSampler, dimension};

use super::super::support::camera;
use super::{
    ARGB32, CLEARED, Camera, ComputeAdapter, DRAWN, FRAGMENT, FRONT, LoadedShader, Mat4,
    MaterialId, OffscreenAdapter, OffscreenHost, OffscreenWork, PassSpec, PlayerKernels,
    ProgramShader, PropertyValue, Quads, RenderTextureId, ResourceKind, SIDE, Settings, ShaderFill,
    Shaders, TargetRef, TextureRef, VERTEX, VariantParameters, Vec3, World, binding,
    constant_buffer, gpu, lens, matrix_member, no_cull, set, shader, slot, snapshot,
    synthetic_shader, target, texture_slot, variant, vector, vector_member, world,
};

const RECONSTRUCT: &str = "
struct Draw {
    vp: mat4x4<f32>, gpu_projection: mat4x4<f32>,
    projection_params: vec4<f32>, z_buffer_params: vec4<f32>,
}
struct Script { inverse_projection: mat4x4<f32>, camera_to_world: mat4x4<f32> }
@group(0) @binding(0) var<uniform> draw: Draw;
@group(0) @binding(1) var<uniform> script: Script;
@group(0) @binding(2) var depth: texture_2d<f32>;
@group(0) @binding(3) var depth_sampler: sampler;
@group(0) @binding(4) var grab: texture_2d<f32>;
@group(0) @binding(5) var grab_sampler: sampler;
struct VOut {
    @builtin(position) position: vec4<f32>,
    @location(0) clip_xy: vec2<f32>, @location(1) ray: vec3<f32>,
}
@vertex fn vs_main(@location(0) position: vec3<f32>, @location(1) uv: vec2<f32>) -> VOut {
    // Place the input quad in XZ, at a distance of 2 with a 90-degree lens.
    let corner = draw.vp * vec4<f32>(4.0 * position.x, 0.0, 4.0 * position.y, 1.0);
    let ray = (script.inverse_projection * vec4<f32>(corner.xyz / corner.w, 1.0)).xyz;
    let projected = draw.gpu_projection * vec4<f32>(ray, 1.0);
    let clip_xy = projected.xy / projected.w;
    return VOut(vec4<f32>(clip_xy.x, -clip_xy.y, 1.0, 1.0), clip_xy, ray);
}
@fragment fn fs_main(in: VOut) -> @location(0) vec4<f32> {
    let depth_uv = 0.5 + 0.5 * in.clip_xy * vec2<f32>(1.0, draw.projection_params.x);
    let grab_uv = 0.5 + 0.5 * in.clip_xy * vec2<f32>(1.0, -1.0);
    let raw = textureSample(depth, depth_sampler, depth_uv).r;
    let eye_depth = 1.0 / (raw * draw.z_buffer_params.z + draw.z_buffer_params.w);
    let point = (script.camera_to_world * vec4<f32>(in.ray * (eye_depth / -in.ray.z), 1.0)).xyz;
    let color = textureSample(grab, grab_sampler, grab_uv);
    return vec4<f32>(f32(point.z > 0.0), f32(eye_depth < 2.0), color.r, 1.0);
}";

fn parameters() -> VariantParameters {
    let stages = VERTEX | FRAGMENT;
    let mut bindings = vec![
        binding("Draw", slot(0, 0, stages), ResourceKind::ConstantBuffer),
        binding("Script", slot(0, 1, stages), ResourceKind::ConstantBuffer),
    ];
    for (name, texture, sampler) in [("_Depth", 2, 3), ("_Grab", 4, 5)] {
        bindings.push(binding(
            name,
            slot(0, texture, FRAGMENT),
            ResourceKind::Texture {
                sampler: Some(slot(0, sampler, FRAGMENT)),
                dimension: 4,
            },
        ));
        bindings.push(binding(
            "",
            slot(0, sampler, FRAGMENT),
            ResourceKind::Sampler { state: 0 },
        ));
    }
    let draw = constant_buffer(
        "Draw",
        160,
        vec![
            matrix_member("unity_MatrixVP", 0),
            matrix_member("glstate_matrix_projection", 64),
            vector_member("_ProjectionParams", 128),
            vector_member("_ZBufferParams", 144),
        ],
    );
    let script = constant_buffer(
        "Script",
        128,
        vec![
            matrix_member("_InverseProjection", 0),
            matrix_member("_CameraToWorld", 64),
        ],
    );
    VariantParameters {
        constant_buffers: vec![draw, script],
        bindings,
    }
}

pub(super) fn reconstruction_shader() -> LoadedShader {
    let synthetic = no_cull(synthetic_shader(
        &[],
        &[PassSpec {
            tags: Vec::new(),
            variants: vec![variant(&[], RECONSTRUCT, "fs_main", parameters())],
        }],
    ));
    let program = ProgramShader::new(synthetic.shader, synthetic.chunks).unwrap();
    LoadedShader {
        passes: program.pass_count(),
        program,
        queue: 2000,
        texture_defaults: Vec::new(),
        declared_defaults: Vec::new(),
        fill: ShaderFill::default(),
    }
}

const BOTTOM: [f32; 4] = [0.0, 0.0, 0.0, 1.0];
const TOP: [f32; 4] = [1.0; 4];

fn depth_target(world: &mut World) -> RenderTextureId {
    world
        .create_render_texture(WorldRenderTexture {
            width: SIDE,
            height: SIDE,
            format: 0,
            depth_bits: 32,
            depth_stencil_format: 0,
            mip_count: 1,
            srgb: false,
            dimension: dimension::TEX_2D,
            volume_depth: 1,
            auto_generate_mips: false,
            sampler: WorldSampler::default(),
            generation: 0,
        })
        .unwrap()
}

fn record(world: &mut World, work: OffscreenWork) {
    world.record_offscreen(work).unwrap();
}

fn bind(world: &mut World, color: TargetRef, depth: Option<RenderTextureId>) {
    record(
        world,
        OffscreenWork::SetRenderTarget {
            color: vec![color],
            depth: depth.map(TargetRef::Render),
            mip: 0,
            face: -1,
            slice: -1,
        },
    );
    record(
        world,
        OffscreenWork::ClearRenderTarget {
            color: true,
            depth: depth.is_some(),
            stencil: false,
            value: CLEARED,
            depth_value: 1.0,
            stencil_value: 0,
        },
    );
}

fn draw(world: &mut World, material: MaterialId, matrix: Mat4) {
    record(
        world,
        OffscreenWork::DrawMesh {
            mesh: FRONT,
            matrix: matrix.to_cols_array(),
            material,
            submesh: 0,
            pass: 0,
            block: None,
            instances: 1,
        },
    );
}

fn reconstruct(
    world: &mut World,
    grab: RenderTextureId,
    depth: RenderTextureId,
    inverse_projection: Mat4,
    camera_to_world: Mat4,
) -> MaterialId {
    let stage = shader(world, "reconstruction");
    let material = world.create_material(stage).unwrap();
    for (name, matrix) in [
        ("_InverseProjection", inverse_projection),
        ("_CameraToWorld", camera_to_world),
    ] {
        set(
            world,
            material,
            PropertyValue::Matrix(name.into(), matrix.to_cols_array()),
        );
    }
    for (name, texture) in [("_Grab", grab), ("_Depth", depth)] {
        set(
            world,
            material,
            PropertyValue::Texture(name.into(), texture_slot(TextureRef::Render(texture))),
        );
    }
    material
}

fn render(world: &mut World, output: TargetRef, inverse_projection: Mat4) -> RenderTextureId {
    let grab = target(world, ARGB32);
    let depth = depth_target(world);
    let composite = target(world, ARGB32);
    let position = 2.0 * Vec3::Y;
    let rotation = Quat::from_rotation_x(std::f32::consts::FRAC_PI_2);
    let camera_to_world = Mat4::from_rotation_translation(rotation, position)
        * Mat4::from_scale(Vec3::new(1.0, 1.0, -1.0));
    let settings = Camera {
        target_texture: match output {
            TargetRef::Render(texture) => Some(texture),
            _ => None,
        },
        ..Camera::default()
    };
    let camera = camera(world, settings, position, rotation);
    record(
        world,
        OffscreenWork::SetupCamera {
            camera,
            view: camera_to_world.inverse().to_cols_array(),
            projection: lens().to_cols_array(),
            target: output,
            buffers: None,
            bind_targets: true,
        },
    );
    bind(world, TargetRef::Render(grab), Some(depth));
    let stage = shader(world, "stage");
    let tint = world.create_material(stage).unwrap();
    vector(world, tint, "_Tint", DRAWN);
    // Geometry fills +Z in the top-down view; the -Z half keeps its clear depth and color.
    let near = Mat4::from_translation(Vec3::new(0.0, 1.0, 0.5))
        * Mat4::from_rotation_x(std::f32::consts::FRAC_PI_2)
        * Mat4::from_scale(Vec3::new(2.0, 1.0, 1.0));
    draw(world, tint, near);
    // Both camera pipelines draw to an intermediate color before copying to their destination.
    bind(world, TargetRef::Render(composite), None);
    let fullscreen = reconstruct(world, grab, depth, inverse_projection, camera_to_world);
    draw(world, fullscreen, Mat4::IDENTITY);
    copy_to_camera(world, composite);
    grab
}

fn copy_to_camera(world: &mut World, source: RenderTextureId) {
    bind(world, TargetRef::CameraTarget, None);
    let stage = shader(world, "screen");
    let copy = world.create_material(stage).unwrap();
    vector(world, copy, "_Tint", [1.0; 4]);
    set(
        world,
        copy,
        PropertyValue::Texture("_Source".into(), texture_slot(TextureRef::Render(source))),
    );
    let quad = Mat4::from_rotation_x(std::f32::consts::FRAC_PI_2)
        * Mat4::from_scale(Vec3::new(4.0, 4.0, 1.0));
    draw(world, copy, quad);
}

fn flush(world: &mut World) -> OffscreenHost {
    let directory = tempfile::tempdir().unwrap();
    let gpu = gpu();
    let settings = Settings {
        screen: Some([SIDE; 2]),
        ..Settings::cameras()
    };
    let mut host = OffscreenHost::new(
        gpu.runtime,
        gpu.arena,
        OffscreenAdapter::with_supply(Shaders, settings),
        ComputeAdapter::new(PlayerKernels::new(directory.path())),
    );
    let outcome = host.flush(&snapshot(world), &Quads).unwrap();
    assert!(
        outcome.report.failures.is_empty(),
        "{:?}",
        outcome.report.failures
    );
    assert!(
        outcome.report.skipped.is_empty(),
        "{:?}",
        outcome.report.skipped
    );
    outcome.apply(world).unwrap();
    host
}

fn read_edges(world: &mut World, request: u64) -> [Vec<f32>; 2] {
    let pixels = world.take_texture_pixels(request).unwrap();
    let stride = SIDE as usize * 4;
    [
        pixels[..stride].to_vec(),
        pixels[pixels.len() - stride..].to_vec(),
    ]
}

#[test]
fn reconstruction_for_a_camera_render_texture_aligns_world_depth_and_grab() {
    let mut world = world();
    let output = target(&mut world, ARGB32);
    let grab = render(&mut world, TargetRef::Render(output), lens().inverse());
    let [source, result] =
        [grab, output].map(|id| world.request_texture_pixels(id, 0, 0, SIDE, SIDE).unwrap());
    flush(&mut world);
    assert_eq!(
        read_edges(&mut world, source),
        [CLEARED.repeat(SIDE as usize), DRAWN.repeat(SIDE as usize)]
    );
    assert_eq!(
        read_edges(&mut world, result),
        [BOTTOM.repeat(SIDE as usize), TOP.repeat(SIDE as usize)],
        "bottom and top storage rows: [positive world Z, near depth, red grab, alpha]",
    );
}

#[test]
fn reconstruction_for_a_presenting_camera_preserves_its_projection_convention() {
    let mut world = world();
    // Preserve the screen projection and verify its depth and grab rows independently.
    render(&mut world, TargetRef::CameraTarget, lens().inverse());
    let image = flush(&mut world).read_screen(0).unwrap();
    for x in 0..SIDE {
        assert_eq!(
            image.pixel(x, 0),
            [0, 255, 255, 255],
            "top: near depth, red grab"
        );
        assert_eq!(
            image.pixel(x, SIDE - 1),
            [255, 0, 0, 255],
            "bottom: clear depth and grab"
        );
    }
}
