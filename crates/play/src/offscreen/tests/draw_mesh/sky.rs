//! The sky of a command buffer on a real adapter (lavapipe in CI): it fills what nearer geometry
//! leaves open, wherever the camera stands, and the view of a sky draw ends with that draw.
//!
//! The camera stands far from the origin and looks down -Z with a 90 degree view. The sky shader
//! writes `_Tint` in the directions of -Z and `_Over` in those of +Z, so a texel tells which way
//! the view it was drawn with looks.

use super::{
    BLUE, GREEN, LEFT, MESH, Mat4, MaterialId, MeshChannel, MeshChannels, MeshRange, OTHER_MESH,
    OffscreenWork, POSITION_AND_UV, PassSpec, RED, RIGHT_QUARTER, RenderTextureId, SIDE,
    SyntheticShader, TargetRef, Vec3, World, draw_mesh, fixed, flat, flush, material, mesh_of,
    no_cull, parameters, record, set_view_projection, stored, synthetic_shader, target, variant,
    world,
};
use worldrunner_world_simulation::graphics::{WorldRenderTexture, WorldSampler};

const SKY_MESH: u64 = (1 << 41) + 7;
const WHITE: [u8; 4] = [255; 4];
const YELLOW: [u8; 4] = [255, 255, 0, 255];
const EYE: Vec3 = Vec3::new(5000.0, 0.0, 0.0);

const WGSL: &str = "
struct Material { tint: vec4<f32>, over: vec4<f32> }
struct Draw { object_to_world: mat4x4<f32>, view_projection: mat4x4<f32> }
@group(0) @binding(0) var<uniform> material: Material;
@group(0) @binding(1) var<uniform> draw: Draw;
struct VOut { @builtin(position) position: vec4<f32>, @location(0) direction: vec3<f32> }
@vertex fn vs_main(@location(0) position: vec3<f32>, @location(1) uv: vec2<f32>) -> VOut {
    var clip = draw.view_projection * (draw.object_to_world * vec4<f32>(position, 1.0));
    clip.y = -clip.y;
    return VOut(clip, position);
}
@fragment fn fs_sky(in: VOut) -> @location(0) vec4<f32> {
    return select(material.over, material.tint, in.direction.z < 0.0);
}";

/// A sky shader: it tests depth with less or equal and writes none.
pub(super) fn sky_shader() -> SyntheticShader {
    let mut spec = variant(&[], WGSL, "fs_sky", parameters());
    spec.channels = POSITION_AND_UV.to_vec();
    let mut shader = no_cull(synthetic_shader(
        &[],
        &[PassSpec {
            tags: Vec::new(),
            variants: vec![spec],
        }],
    ));
    shader.shader.parsed.sub_shaders[0].passes[0]
        .state
        .depth
        .write = fixed(0.0);
    shader
}
/// A sky shader whose second pass keeps the rightmost column of visible fragments.
pub(super) fn two_pass_sky_shader() -> SyntheticShader {
    let mut first = variant(&[], WGSL, "fs_sky", parameters());
    first.channels = POSITION_AND_UV.to_vec();
    let source = format!(
        "{WGSL}\n@fragment fn fs_second(in: VOut) -> @location(0) vec4<f32> {{ if (in.direction.x < 0.25) {{ discard; }} return select(vec4<f32>(0.0, 0.0, 0.0, 1.0), vec4<f32>(1.0, 1.0, 0.0, 1.0), material.over.x > 0.5); }}"
    );
    let mut second = variant(&[], &source, "fs_second", parameters());
    second.channels = POSITION_AND_UV.to_vec();
    let mut shader = no_cull(synthetic_shader(
        &[],
        &[
            PassSpec {
                tags: Vec::new(),
                variants: vec![first],
            },
            PassSpec {
                tags: Vec::new(),
                variants: vec![second],
            },
        ],
    ));
    for pass in &mut shader.shader.parsed.sub_shaders[0].passes {
        pass.state.depth.write = fixed(0.0);
    }
    shader
}

/// A box from -0.5 to 0.5 on each axis.
fn sky_box() -> MeshChannels {
    let corners = (0..8)
        .flat_map(|corner| [0, 1, 2].map(|axis| if corner >> axis & 1 == 1 { 0.5 } else { -0.5 }));
    MeshChannels {
        generation: 1,
        vertex_count: 8,
        channels: vec![
            MeshChannel {
                number: 0,
                dimension: 3,
                data: corners.collect(),
            },
            MeshChannel {
                number: 4,
                dimension: 2,
                data: vec![0.0; 16],
            },
        ],
        indices: vec![
            0, 1, 2, 2, 1, 3, 4, 5, 6, 6, 5, 7, 0, 1, 4, 4, 1, 5, 2, 3, 6, 6, 3, 7, 0, 2, 4, 4, 2,
            6, 1, 3, 5, 5, 3, 7,
        ],
        ranges: vec![MeshRange {
            start: 0,
            count: 36,
            base_vertex: 0,
            topology: 0,
        }],
    }
}

fn projection() -> Mat4 {
    glam::camera::rh::proj::opengl::perspective(std::f32::consts::FRAC_PI_2, 1.0, 0.1, 100.0)
}

/// A colour and a depth target bound and cleared, the view of the camera set, and a red mesh ten
/// units ahead over the left half of the view.
fn scene() -> (World, RenderTextureId) {
    scene_with_projection(projection())
}

/// `ahead(10.0)` scales the mesh tenfold, so these extents become the middle half of clip space.
const CENTER: super::Rectangle = super::Rectangle {
    x: (-0.05, 0.05),
    y: (-0.05, 0.05),
};

fn scene_with_projection(projection: Mat4) -> (World, RenderTextureId) {
    let mut world = world();
    let drawn = target(&mut world, super::ARGB32);
    let depth = world
        .create_render_texture(WorldRenderTexture {
            width: SIDE,
            height: SIDE,
            format: 0,
            depth_bits: 32,
            depth_stencil_format: 0,
            mip_count: 1,
            srgb: false,
            dimension: 2,
            volume_depth: 1,
            auto_generate_mips: false,
            sampler: WorldSampler::default(),
            generation: 0,
        })
        .unwrap();
    record(
        &mut world,
        OffscreenWork::SetRenderTarget {
            color: vec![TargetRef::Render(drawn)],
            depth: Some(TargetRef::Render(depth)),
            mip: 0,
            face: -1,
            slice: -1,
        },
    );
    record(
        &mut world,
        OffscreenWork::ClearRenderTarget {
            color: true,
            depth: true,
            stencil: false,
            value: [0.0, 0.0, 0.0, 1.0],
            depth_value: 1.0,
            stencil_value: 0,
        },
    );
    set_view_projection(&mut world, Mat4::from_translation(-EYE), projection);
    let red = flat(&mut world, [1.0, 0.0, 0.0, 1.0]);
    draw_mesh(&mut world, MESH, ahead(10.0), red, 0, -1);
    (world, drawn)
}

/// Places a mesh of clip space extents over the same part of the camera's view, `distance` ahead.
fn ahead(distance: f32) -> Mat4 {
    Mat4::from_translation(EYE - Vec3::Z * distance) * Mat4::from_scale(Vec3::splat(distance))
}

fn sky_material(world: &mut World) -> MaterialId {
    material(world, "sky", [0.0, 0.0, 1.0, 1.0], [1.0; 4])
}

fn draw_sky(world: &mut World, material: MaterialId, matrices: Option<[Mat4; 2]>) {
    record(
        world,
        OffscreenWork::DrawSkybox {
            mesh: SKY_MESH,
            material,
            view: matrices.map(|[view, _]| view.to_cols_array()),
            projection: matrices.map(|[_, projection]| projection.to_cols_array()),
        },
    );
}

fn run(world: &mut World, drawn: RenderTextureId, nearer: super::Rectangle) -> Vec<[u8; 4]> {
    let meshes = stored([
        (MESH, mesh_of(&[nearer])),
        (OTHER_MESH, mesh_of(&[RIGHT_QUARTER])),
        (SKY_MESH, sky_box()),
    ]);
    let run = flush(world, drawn, &meshes);
    assert!(
        run.outcome.report.failures.is_empty(),
        "failures: {:?}; causes: {:?}; examples: {:?}",
        run.outcome.report.failures,
        run.outcome.report.causes,
        run.outcome.report.examples
    );
    assert!(
        run.outcome.report.skipped.is_empty(),
        "{:?}",
        run.outcome.report.skipped
    );
    run.texels
}

#[test]
fn the_sky_fills_the_view_behind_nearer_geometry_around_a_camera_far_from_the_origin() {
    let (mut world, drawn) = scene();
    let sky = sky_material(&mut world);
    draw_sky(&mut world, sky, None);

    assert_eq!(
        run(&mut world, drawn, LEFT),
        [RED, RED, BLUE, BLUE].repeat(SIDE as usize)
    );
}

#[test]
fn the_matrices_of_a_sky_draw_end_with_it() {
    let (mut world, drawn) = scene();
    let sky = sky_material(&mut world);
    let back = Mat4::from_rotation_y(std::f32::consts::PI) * Mat4::from_translation(-EYE);
    draw_sky(&mut world, sky, Some([back, projection()]));
    let green = flat(&mut world, [0.0, 1.0, 0.0, 1.0]);
    draw_mesh(&mut world, OTHER_MESH, ahead(90.0), green, 0, -1);

    assert_eq!(
        run(&mut world, drawn, LEFT),
        [RED, RED, WHITE, GREEN].repeat(SIDE as usize),
        "the sky looks back, and the mesh near the far plane is drawn over it ahead of the camera"
    );
}
#[test]
fn every_sky_material_pass_draws_behind_nearer_geometry() {
    let (mut world, drawn) = scene();
    let sky = material(&mut world, "sky_two_pass", [0.0, 0.0, 1.0, 1.0], [1.0; 4]);
    draw_sky(&mut world, sky, None);

    let pixels = run(&mut world, drawn, LEFT);
    assert_eq!(
        pixels,
        [RED, RED, BLUE, YELLOW].repeat(SIDE as usize),
        "each row keeps nearer geometry, then the first-pass sky, then the second-pass sky"
    );
}

#[test]
fn orthographic_sky_covers_the_corners_behind_nearer_geometry() {
    let projection = Mat4::from_cols(
        glam::Vec4::new(1.0, 0.0, 0.0, 0.0),
        glam::Vec4::new(0.0, 1.0, 0.0, 0.0),
        glam::Vec4::new(0.0, 0.0, -2.0 / 99.9, 0.0),
        glam::Vec4::new(0.0, 0.0, -100.1 / 99.9, 1.0),
    );
    let (mut world, drawn) = scene_with_projection(projection);
    let sky = sky_material(&mut world);
    draw_sky(&mut world, sky, None);

    let pixels = run(&mut world, drawn, CENTER);
    assert_eq!(
        pixels,
        [
            BLUE, BLUE, BLUE, BLUE, BLUE, RED, RED, BLUE, BLUE, RED, RED, BLUE, BLUE, BLUE, BLUE,
            BLUE,
        ],
        "only the middle 2-by-2 texels are covered by nearer geometry"
    );
}
