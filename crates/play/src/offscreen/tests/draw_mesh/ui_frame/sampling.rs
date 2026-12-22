//! A stored image's filter mode reaches the drawn result: one opaque column and two transparent
//! ones, stretched across a run, keep a hard edge with point filtering and blend with bilinear.

use worldrunner_disunity_runtime::{MeshChannels, PlayerTexture, TextureDimension, TextureSampler};

use super::super::{
    FRAGMENT, PassSpec, ResourceKind, SyntheticShader, VERTEX, VariantParameters, binding,
    constant_buffer, matrix_member, no_cull, shader, slot, synthetic_shader, variant,
};
use super::{Atlas, frame_snapshot, material, plan, quad, world};
use crate::offscreen::assets::{AssetError, Assets};
use worldrunner_world_simulation::ui::UiTexture;

const IMAGE: u64 = 1 << 40;
const MAIN: &str = "_MainTex";
const WGSL: &str = "
struct Draw { view_projection: mat4x4<f32> }
@group(0) @binding(0) var<uniform> draw: Draw;
@group(0) @binding(1) var image: texture_2d<f32>;
@group(0) @binding(2) var image_sampler: sampler;
struct VOut {
    @builtin(position) position: vec4<f32>,
    @location(0) uv: vec2<f32>,
}
@vertex fn vs_main(@location(0) position: vec3<f32>, @location(1) uv: vec2<f32>) -> VOut {
    var projected = draw.view_projection * vec4<f32>(position, 1.0);
    projected.y = -projected.y;
    return VOut(projected, uv);
}
@fragment fn fs_main(in: VOut) -> @location(0) vec4<f32> {
    return textureSampleLevel(image, image_sampler, in.uv, 0.0);
}";

pub(in super::super) fn sampling_pass() -> SyntheticShader {
    let params = VariantParameters {
        constant_buffers: vec![constant_buffer(
            "Draw",
            64,
            vec![matrix_member("unity_MatrixVP", 0)],
        )],
        bindings: vec![
            binding("Draw", slot(0, 0, VERTEX), ResourceKind::ConstantBuffer),
            binding(
                MAIN,
                slot(0, 1, FRAGMENT),
                ResourceKind::Texture {
                    sampler: Some(slot(0, 2, FRAGMENT)),
                    dimension: 4,
                },
            ),
            binding("", slot(0, 2, FRAGMENT), ResourceKind::Sampler { state: 0 }),
        ],
    };
    let mut spec = variant(&[], WGSL, "fs_main", params);
    spec.channels = worldrunner_render_program::unity::synthetic::shaders::POSITION_AND_UV.to_vec();
    no_cull(synthetic_shader(
        &[],
        &[PassSpec {
            tags: vec![],
            variants: vec![spec],
        }],
    ))
}

struct Strip {
    sampler: TextureSampler,
}

impl Assets for Strip {
    fn mesh(&self, _: u64, _: u64) -> Result<Option<MeshChannels>, AssetError> {
        Ok(None)
    }

    fn texture(&self, identity: u64, known: u64) -> Result<Option<PlayerTexture>, AssetError> {
        if identity != IMAGE || known == 1 {
            return Ok(None);
        }
        Ok(Some(PlayerTexture {
            format: 4,
            width: 3,
            height: 1,
            mips: 1,
            linear: true,
            generation: 1,
            distance_spread: 0,
            depth: 0,
            dimension: TextureDimension::D2,
            graphics_format: 0,
            bytes: [255, 255, 255, 255, 0, 0, 0, 0, 0, 0, 0, 0].to_vec(),
        }))
    }

    fn sampler(&self, _: u64) -> Result<Option<TextureSampler>, AssetError> {
        Ok(Some(self.sampler))
    }
}

fn run(filter: u32) -> Atlas {
    let mut world = world();
    let shader_id = shader(&mut world, "ui_sampling");
    let id = world.create_material(shader_id).unwrap();
    let used = material(&world, id);
    let (plan, layers) = plan(vec![quad(
        Some(used),
        Some(UiTexture::Image(IMAGE)),
        [0., 0., 8., 1.],
    )]);
    let (frame, snapshot, _) = frame_snapshot(&mut world, &plan, &layers);
    let assets = Strip {
        sampler: TextureSampler {
            generation: 1,
            wrap_u: 1,
            wrap_v: 1,
            wrap_w: 1,
            filter,
            aniso_level: 1,
            mip_bias: 0.0,
        },
    };
    super::flush_atlas(&frame, snapshot, &assets)
}

#[test]
fn a_point_filtered_strip_draws_a_hard_edge() {
    let atlas = run(0);
    assert!(
        atlas.outcome.report.failures.is_empty(),
        "{:?}",
        atlas.outcome.report.examples
    );
    let row: Vec<[u8; 4]> = (0..8).map(|column| atlas.at(column, 0)).collect();
    assert!(
        row.iter()
            .all(|pixel| *pixel == [255; 4] || *pixel == [0; 4]),
        "point filtering keeps whole texels: {row:?}"
    );
    assert!(
        row.contains(&[255; 4]) && row.contains(&[0; 4]),
        "the strip spans the run: {row:?}"
    );
}

#[test]
fn a_bilinear_filtered_strip_blends_the_edge() {
    let atlas = run(1);
    assert!(
        atlas.outcome.report.failures.is_empty(),
        "{:?}",
        atlas.outcome.report.examples
    );
    let row: Vec<[u8; 4]> = (0..8).map(|column| atlas.at(column, 0)).collect();
    assert!(
        row.iter().any(|pixel| pixel[0] > 0 && pixel[0] < 255),
        "bilinear filtering blends the opaque column into the transparent ones: {row:?}"
    );
}
