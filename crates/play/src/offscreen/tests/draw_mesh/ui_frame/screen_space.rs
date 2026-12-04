use worldrunner_disunity_runtime::{MeshChannels, PlayerTexture, TextureDimension, TextureSampler};
use worldrunner_render_program::unity::synthetic::shaders::POSITION_AND_UV;
use worldrunner_world_simulation::graphics::TextureRef;

use super::super::super::ordered_globals_gpu::set_last;
use super::super::{
    FRAGMENT, PassSpec, ResourceKind, SyntheticShader, VariantParameters, binding, flat,
    material as shader_material, no_cull, parameters, slot, synthetic_shader, variant,
};
use super::{Atlas, draw, material as ui_material, plan, quad, stored, world};
use crate::offscreen::assets::{AssetError, Assets};

const SCREEN_GRADIENT: u64 = (1 << 42) + 17;
const SHADER: &str = "
struct Material { tint: vec4<f32>, over: vec4<f32> }
struct Draw { object_to_world: mat4x4<f32>, view_projection: mat4x4<f32> }
@group(0) @binding(0) var<uniform> material: Material;
@group(0) @binding(1) var<uniform> draw: Draw;
@group(0) @binding(2) var gradient: texture_2d<f32>;
@group(0) @binding(3) var gradient_sampler: sampler;
struct VOut {
    @builtin(position) position: vec4<f32>,
    @location(0) clip_position: vec4<f32>,
    @location(1) uv: vec2<f32>,
}
@vertex fn vs_main(@location(0) position: vec3<f32>, @location(1) uv: vec2<f32>) -> VOut {
    var clip = draw.view_projection * (draw.object_to_world * vec4<f32>(position, 1.0));
    clip.y = -clip.y;
    return VOut(clip, clip, uv);
}
@fragment fn fs_gradient(in: VOut) -> @location(0) vec4<f32> {
    // The view-projection and the vertex stage each negate Y. This varying is
    // already bottom-first, like the screen texture.
    let uv = in.clip_position.xy / in.clip_position.w * 0.5 + vec2<f32>(0.5);
    return material.tint * textureSampleLevel(gradient, gradient_sampler, uv, 0.0);
}
@fragment fn fs_position(in: VOut) -> @location(0) vec4<f32> {
    let low = in.position.xy == vec2<f32>(3.5, 2.5);
    let high = in.position.xy == vec2<f32>(4.5, 3.5);
    let valid = (low.x || high.x) && (low.y || high.y);
    return material.tint * vec4<f32>(f32(high.x), f32(high.y), f32(valid), 1.0);
}
@fragment fn fs_mask(in: VOut) -> @location(0) vec4<f32> {
    if in.position.x < 3.0 || in.position.y < 4.0 { discard; }
    return material.tint;
}";

pub(in super::super) fn gradient_shader() -> SyntheticShader {
    let mut params = parameters();
    params.bindings.extend([
        binding(
            "_Last",
            slot(0, 2, FRAGMENT),
            ResourceKind::Texture {
                sampler: Some(slot(0, 3, FRAGMENT)),
                dimension: 4,
            },
        ),
        binding("", slot(0, 3, FRAGMENT), ResourceKind::Sampler { state: 0 }),
    ]);
    synthetic("fs_gradient", params)
}

pub(in super::super) fn position_shader() -> SyntheticShader {
    synthetic("fs_position", parameters())
}

pub(in super::super) fn mask_shader() -> SyntheticShader {
    synthetic("fs_mask", parameters())
}

fn synthetic(fragment: &'static str, params: VariantParameters) -> SyntheticShader {
    let mut spec = variant(&[], SHADER, fragment, params);
    spec.channels = POSITION_AND_UV.to_vec();
    no_cull(synthetic_shader(
        &[],
        &[PassSpec {
            tags: Vec::new(),
            variants: vec![spec],
        }],
    ))
}

struct ScreenGradient;

impl Assets for ScreenGradient {
    fn mesh(&self, _: u64, _: u64) -> Result<Option<MeshChannels>, AssetError> {
        Ok(None)
    }

    fn texture(&self, identity: u64, known: u64) -> Result<Option<PlayerTexture>, AssetError> {
        if identity != SCREEN_GRADIENT || known == 1 {
            return Ok(None);
        }
        let bytes = (0..8)
            .flat_map(|y| (0..8).flat_map(move |x| [x * 32, y * 32, 0, 255]))
            .collect();
        Ok(Some(PlayerTexture {
            format: 4,
            width: 8,
            height: 8,
            mips: 1,
            linear: true,
            generation: 1,
            distance_spread: 0,
            depth: 0,
            dimension: TextureDimension::D2,
            graphics_format: 0,
            bytes,
        }))
    }

    fn sampler(&self, _: u64) -> Result<Option<TextureSampler>, AssetError> {
        Ok(None)
    }
}

fn texels(atlas: &Atlas, rect: [u32; 4]) -> Vec<[u8; 4]> {
    let [x, y, width, height] = rect;
    (y..y + height)
        .flat_map(|row| (x..x + width).map(move |column| atlas.at(column, row)))
        .collect()
}

#[test]
fn ui_material_samples_global_gradient_at_its_screen_position_from_a_nonzero_atlas_slot() {
    let mut world = world();
    let first_id = flat(&mut world, [1.0, 0.0, 0.0, 1.0]);
    let screen_id = shader_material(&mut world, "ui_screen_gradient", [1.0; 4], [0.0; 4]);
    set_last(&mut world, TextureRef::Asset(SCREEN_GRADIENT));
    let (plan, layers) = plan(vec![
        quad(Some(ui_material(&world, first_id)), None, [0., 0., 2., 2.]),
        quad(None, None, [0., 0., 1., 1.]),
        quad(Some(ui_material(&world, screen_id)), None, [3., 2., 2., 2.]),
    ]);
    assert_eq!(layers.runs[1].atlas, [2, 0, 2, 2]);
    let atlas = draw(&mut world, &plan, &layers, &ScreenGradient);
    assert!(
        atlas.outcome.report.failures.is_empty(),
        "{:?}",
        atlas.outcome.report
    );
    // Screen pixel centers (3.5, 2.5) through (4.5, 3.5) hit the centers of
    // gradient texels (3, 2) through (4, 3). The sRGB atlas encodes linear
    // bytes 64, 96 and 128 as 137, 165 and 188; readback returns stored bytes.
    assert_eq!(
        texels(&atlas, layers.runs[1].atlas),
        [
            [165, 137, 0, 255],
            [188, 137, 0, 255],
            [165, 165, 0, 255],
            [188, 165, 0, 255]
        ]
    );
}

#[test]
fn ui_material_fragment_position_is_the_original_screen_pixel_position() {
    let mut world = world();
    let screen_id = shader_material(&mut world, "ui_screen_position", [1.0; 4], [0.0; 4]);
    let (plan, layers) = plan(vec![quad(
        Some(ui_material(&world, screen_id)),
        None,
        [3., 2., 2., 2.],
    )]);
    let atlas = draw(&mut world, &plan, &layers, &stored([]));
    assert!(
        atlas.outcome.report.failures.is_empty(),
        "{:?}",
        atlas.outcome.report
    );
    // Blue confirms both coordinates match exact screen pixel centers. Red and
    // green identify the column and row, using endpoints that survive sRGB exactly.
    assert_eq!(
        texels(&atlas, layers.runs[0].atlas),
        [
            [0, 0, 255, 255],
            [255, 0, 255, 255],
            [0, 255, 255, 255],
            [255; 4]
        ]
    );
}

#[test]
fn a_later_overlapping_run_copies_only_its_screen_mask_into_its_own_slot() {
    const CLEAR: [u8; 4] = [0; 4];
    const GREEN: [u8; 4] = [0, 255, 0, 255];
    let mut world = world();
    let red = flat(&mut world, [1.0, 0.0, 0.0, 1.0]);
    let masked = shader_material(&mut world, "ui_screen_mask", [0.0, 1.0, 0.0, 1.0], [0.0; 4]);
    let (plan, layers) = plan(vec![
        quad(Some(ui_material(&world, red)), None, [0., 0., 8., 8.]),
        quad(None, None, [0., 0., 1., 1.]),
        quad(Some(ui_material(&world, masked)), None, [1., 2., 4., 4.]),
    ]);
    let [first, second] = layers.runs.as_slice() else {
        panic!("expected two runs");
    };
    assert_ne!(second.atlas[1], second.bounds[1]);
    let atlas = draw(&mut world, &plan, &layers, &stored([]));
    assert!(
        atlas.outcome.report.failures.is_empty(),
        "{:?}",
        atlas.outcome.report
    );
    assert!(atlas.is(first.atlas, [255, 0, 0, 255]));
    // Only the upper right 2x2 of the second run survives the screen-position
    // mask. The rest must be transparent even though the first run drew there.
    assert_eq!(
        texels(&atlas, second.atlas),
        [
            CLEAR, CLEAR, CLEAR, CLEAR, CLEAR, CLEAR, CLEAR, CLEAR, CLEAR, CLEAR, GREEN, GREEN,
            CLEAR, CLEAR, GREEN, GREEN
        ]
    );
}
