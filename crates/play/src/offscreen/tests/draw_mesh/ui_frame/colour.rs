//! Compare authored screen UI and world-canvas pixels in linear RGBA8.

use worldrunner_render_program::unity::synthetic::placed::placed_blit_parameters;

use super::super::super::lists::{cull, draw, drawing};
use super::super::super::support::render_texture;
use super::super::{
    PassSpec, SyntheticShader, bind_and_clear, no_cull, shader, synthetic_shader, variant,
};
use super::clip_rect::{IMAGE, SolidImage};
use super::*;

const TEXEL: [u8; 4] = [192, 128, 64, 255];
const WGSL: &str = "
struct Draw { object_to_world: mat4x4<f32>, view_projection: mat4x4<f32> }
@group(0) @binding(1) var<uniform> draw: Draw;
@group(0) @binding(2) var image: texture_2d<f32>;
@group(0) @binding(3) var image_sampler: sampler;
struct VOut {
    @builtin(position) position: vec4<f32>,
    @location(0) uv: vec2<f32>,
    @location(1) colour: vec4<f32>,
}
@vertex fn vs_main(@location(0) position: vec3<f32>, @location(1) uv: vec2<f32>,
                   @location(2) colour: vec4<f32>) -> VOut {
    var clip = draw.view_projection * draw.object_to_world * vec4<f32>(position, 1.0);
    clip.y = -clip.y;
    return VOut(clip, uv, colour);
}
@fragment fn fs_main(in: VOut) -> @location(0) vec4<f32> {
    return textureSampleLevel(image, image_sampler, in.uv, 0.0) * in.colour;
}";

pub(in super::super) fn sampling_pass() -> SyntheticShader {
    let mut parameters = placed_blit_parameters("_MainTex");
    parameters.bindings.remove(0);
    parameters.constant_buffers.remove(0);
    let mut spec = variant(&[], WGSL, "fs_main", parameters);
    spec.channels.push([3, 2]);
    no_cull(synthetic_shader(
        &[],
        &[PassSpec {
            tags: vec![],
            variants: vec![spec],
        }],
    ))
}

fn world_canvas(world: &mut World, id: MaterialId, vertex: [f32; 4], tint: [f32; 4]) {
    let root = world.create_object(ObjectDesc::default()).unwrap();
    world
        .add_component(root, ComponentDesc::RectTransform(RectTransform::default()))
        .unwrap();
    world
        .add_component(root, ComponentDesc::Canvas(Canvas::default()))
        .unwrap();
    let vertices = square(0.75)
        .vertices()
        .iter()
        .map(|v| UiVertex {
            color: vertex,
            ..*v
        })
        .collect();
    let geometry = UiGeometry::new(vertices, vec![0, 1, 2, 2, 3, 0]).unwrap();
    ui_element(
        world,
        root,
        vec![ComponentDesc::CanvasRenderer(CanvasRenderer {
            geometry: Some(geometry.into()),
            material_count: 1,
            world_material: Some(id),
            authored_texture: Some(UiTexture::Image(IMAGE)),
            color: tint,
            ..CanvasRenderer::default()
        })],
    );
}

fn render_world(world: &mut World) -> u64 {
    let target = render_texture(world, [SIDE; 2]);
    bind_and_clear(world, target);
    identity_view(world);
    cull(world, 5, u32::MAX, vec![]);
    draw(world, drawing(&["SRPDefaultUnlit"]));
    world
        .request_texture_pixels(target, SIDE / 2, SIDE / 2, 1, 1)
        .unwrap()
}

fn compare_canvas_pixels([vertex_alpha, tint_alpha]: [f32; 2], expected_alpha: u8) {
    let mut world = world();
    let shade = shader(&mut world, "ui_colour");
    let id = world.create_material(shade).unwrap();
    let vertex = [0.24, 0.32, 0.40, vertex_alpha];
    let tint = [0.5, 0.625, 0.75, tint_alpha];
    world_canvas(&mut world, id, vertex, tint);
    let world_read = render_world(&mut world);
    let mut screen = quad(
        Some(material(&world, id)),
        Some(UiTexture::Image(IMAGE)),
        [0., 0., 8., 8.],
    );
    screen.corner_colors = Some([vertex; 4]);
    screen.color = tint;
    let (plan, layers) = plan(vec![screen]);
    let (frame, mut snapshot, _) = frame_snapshot(&mut world, &plan, &layers);
    // Give the screen scratch and atlas the same linear storage format as the world target.
    for texture in snapshot.render_textures.values_mut().filter(|tex| tex.srgb) {
        texture.format = 8; // R8G8B8A8_UNorm
        texture.srgb = false;
    }
    let atlas = flush_atlas(&frame, snapshot, &SolidImage(TEXEL));
    let outcome = &atlas.outcome;
    assert!(
        outcome.report.failures.is_empty(),
        "{:?} {:?}",
        outcome.report.failures,
        outcome.report.examples
    );
    assert_eq!(outcome.report.list_draws[0].drawn, 1);
    let [x, y, w, h] = layers.runs[0].atlas;
    let screen = atlas.at(x + w / 2, y + h / 2);
    assert_eq!(
        screen,
        [3, 4, 5, expected_alpha],
        "screen shader samples the texture and decodes the RGB product once"
    );
    let world = &outcome
        .pixels
        .iter()
        .find(|read| read.request == world_read)
        .unwrap()
        .rgba;
    let world = std::array::from_fn(|channel| byte(world[channel]));
    assert_eq!(
        world, screen,
        "world canvas and authored screen UI must match in linear RGBA8"
    );
}

#[test]
fn world_canvas_matches_authored_screen_colour_opaque() {
    compare_canvas_pixels([1., 1.], 255);
}

#[test]
fn world_canvas_matches_authored_screen_colour_fractional_alpha() {
    compare_canvas_pixels([0.5, 0.75], 96);
}
