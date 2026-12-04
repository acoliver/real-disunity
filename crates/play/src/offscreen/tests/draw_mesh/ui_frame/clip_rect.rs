//! A source-authored atlas pass that samples a stored image only inside its draw's clip.

use std::collections::{BTreeMap, BTreeSet};

use worldrunner_disunity_runtime::{MeshChannels, PlayerTexture, TextureDimension, TextureSampler};
use worldrunner_render_program::layers::Layers;
use worldrunner_render_program::unity::constants::pack_variant_buffer;
use worldrunner_render_program::unity::shader::{PassSelector, ProgramShader};
use worldrunner_render_program::unity::synthetic::shaders::POSITION_AND_UV;
use worldrunner_world_simulation::graphics::ShaderProperties;
use worldrunner_world_simulation::ui::presentation::{
    UiDraw, UiLayers, UiMaterial, UiPresentation,
};

use crate::offscreen::assets::{AssetError, Assets};

use super::super::{
    FRAGMENT, PassSpec, ResourceKind, SyntheticShader, VERTEX, VariantParameters, binding,
    constant_buffer, matrix_member, no_cull, shader, slot, synthetic_shader, variant,
    vector_member,
};
use super::{
    OffscreenWork, RED, SIDE, UiTexture, World, ZERO, flush_atlas, joined, material, plan, quad,
    world,
};
use crate::offscreen::{ids, properties};
use crate::player_textures::FIRST_PLAYER_TEXTURE;

const IMAGE: u64 = FIRST_PLAYER_TEXTURE;
const CLIP: &str = "_ClipRect";
const MAIN: &str = "_MainTex";

const WGSL: &str = "
struct Draw { view_projection: mat4x4<f32> }
struct Clip { rect: vec4<f32> }
@group(0) @binding(0) var<uniform> draw: Draw;
@group(0) @binding(1) var<uniform> clip: Clip;
@group(0) @binding(2) var image: texture_2d<f32>;
@group(0) @binding(3) var image_sampler: sampler;
struct VOut {
    @builtin(position) position: vec4<f32>,
    @location(0) uv: vec2<f32>,
    @location(1) pixel: vec2<f32>,
}
@vertex fn vs_main(@location(0) position: vec3<f32>, @location(1) uv: vec2<f32>) -> VOut {
    var projected = draw.view_projection * vec4<f32>(position, 1.0);
    projected.y = -projected.y;
    return VOut(projected, uv, position.xy);
}
@fragment fn fs_clip(in: VOut) -> @location(0) vec4<f32> {
    if any(in.pixel < clip.rect.xy) || any(in.pixel > clip.rect.zw) { discard; }
    return textureSampleLevel(image, image_sampler, in.uv, 0.0);
}";

pub(in super::super) fn sampling_pass() -> SyntheticShader {
    let params = VariantParameters {
        constant_buffers: vec![
            constant_buffer("Draw", 64, vec![matrix_member("unity_MatrixVP", 0)]),
            constant_buffer("Clip", 16, vec![vector_member(CLIP, 0)]),
        ],
        bindings: vec![
            binding("Draw", slot(0, 0, VERTEX), ResourceKind::ConstantBuffer),
            binding("Clip", slot(0, 1, FRAGMENT), ResourceKind::ConstantBuffer),
            binding(
                MAIN,
                slot(0, 2, FRAGMENT),
                ResourceKind::Texture {
                    sampler: Some(slot(0, 3, FRAGMENT)),
                    dimension: 4,
                },
            ),
            binding("", slot(0, 3, FRAGMENT), ResourceKind::Sampler { state: 0 }),
        ],
    };
    let mut spec = variant(&[], WGSL, "fs_clip", params);
    spec.channels = POSITION_AND_UV.to_vec();
    no_cull(synthetic_shader(
        &[],
        &[PassSpec {
            tags: vec![],
            variants: vec![spec],
        }],
    ))
}

fn image_quad(material: UiMaterial, rect: [f32; 4]) -> UiDraw {
    let mut draw = quad(Some(material), Some(UiTexture::Image(IMAGE)), rect);
    for corner in &mut draw.corners {
        corner[2] = 100.;
    }
    draw
}

fn fixture(world: &mut World) -> (UiPresentation, UiLayers) {
    let shader = shader(world, "ui_clip");
    let id = world.create_material(shader).unwrap();
    let used = material(world, id);
    let mut clipped = image_quad(used, [2., 1., 6., 7.]);
    clipped.clip_rect = [3, 2, 3, 4];
    let mut without_image = clipped.clone();
    without_image.texture = None;
    plan(vec![
        image_quad(used, [1., 1., 2., 2.]),
        quad(None, None, [0., 0., 1., 1.]),
        image_quad(used, [2., 1., 6., 7.]),
        clipped,
        without_image,
    ])
}

#[test]
fn material_clip_rect_packs_viewport_values_with_or_without_a_span_image() {
    let mut world = world();
    let (plan, layers) = fixture(&mut world);
    assert_eq!(layers.runs[1].atlas, [2, 0, 6, 7]);
    assert_eq!(layers.runs[2].atlas, [0, 7, 3, 4]);
    let (frame, snapshot, host_work) = joined(&mut world, &plan, &layers);
    assert_eq!(
        snapshot.work.len(),
        host_work,
        "atlas registration preserves host work"
    );
    let synthetic = sampling_pass();
    let mut shader = ProgramShader::new(synthetic.shader, synthetic.chunks).unwrap();
    let pass = shader.resolve(&PassSelector::Index(0), &[]).unwrap();
    let clip = pass
        .variant
        .parameters
        .constant_buffers
        .iter()
        .find(|buffer| buffer.name == "Clip")
        .unwrap();
    let available = BTreeSet::from([IMAGE]);
    let refused = BTreeMap::new();
    let mut textures = properties::Textures::new(&snapshot.render_textures, &available, &refused);
    let empty = ShaderProperties::default();
    let draws: Vec<_> = frame
        .draws(None)
        .expect("the fixture has non-camera UI spans")
        .iter()
        .filter_map(|work| match work {
            OffscreenWork::DrawMesh { block, .. } => Some(block.as_deref().unwrap_or(&empty)),
            _ => None,
        })
        .collect();
    let viewport = [
        0.,
        0.,
        f32::from(u16::try_from(SIDE).unwrap()),
        f32::from(u16::try_from(SIDE).unwrap()),
    ];
    let clipped = [3., 2., 6., 6.];
    let expected = [
        (viewport, true),
        (viewport, true),
        (clipped, true),
        (clipped, false),
    ];
    assert_eq!(draws.len(), expected.len());
    let packed: Vec<_> = draws
        .into_iter()
        .zip(expected)
        .map(|(block, (_, has_image))| {
            let layer = properties::layer(block, &mut textures);
            let sources = [&layer];
            let layers = Layers::new(&sources);
            assert_eq!(
                layers.texture(MAIN).map(|t| t.texture),
                if has_image {
                    ids::stored_texture(IMAGE)
                } else {
                    None
                }
            );
            let packed = pack_variant_buffer(clip, &layers.values(), 16).unwrap();
            let values = std::array::from_fn(|i| {
                f32::from_le_bytes(packed.bytes[4 * i..4 * i + 4].try_into().unwrap())
            });
            (values, packed.missing)
        })
        .collect();
    assert_eq!(packed, expected.map(|(rect, _)| (rect, Vec::new())));
}

struct OpaqueImage;

impl Assets for OpaqueImage {
    fn mesh(&self, _: u64, _: u64) -> Result<Option<MeshChannels>, AssetError> {
        Ok(None)
    }

    fn texture(&self, identity: u64, known: u64) -> Result<Option<PlayerTexture>, AssetError> {
        Ok((identity == IMAGE && known != 1).then(|| PlayerTexture {
            format: 4,
            width: 1,
            height: 1,
            mips: 1,
            linear: true,
            generation: 1,
            distance_spread: 0,
            depth: 0,
            dimension: TextureDimension::D2,
            graphics_format: 0,
            bytes: RED.to_vec(),
        }))
    }

    fn sampler(&self, _: u64) -> Result<Option<TextureSampler>, AssetError> {
        Ok(None)
    }
}

#[test]
fn material_clip_rect_gates_coverage_in_original_vertex_space() {
    let mut world = world();
    let (plan, mut layers) = fixture(&mut world);
    // Widen the clipped run's raster bounds so the atlas viewport does not do the shader's job.
    let run = &mut layers.runs[2];
    run.spans.truncate(1);
    run.bounds = [2, 1, 6, 7];
    run.atlas = [0, 7, 6, 7];
    let (frame, snapshot, _) = joined(&mut world, &plan, &layers);
    let atlas = flush_atlas(&frame, snapshot, &OpaqueImage);
    assert!(
        atlas.outcome.report.failures.is_empty(),
        "{:?}",
        atlas.outcome.report.examples
    );
    assert_eq!(atlas.at(2, 0), RED, "unclipped interior");
    assert_eq!(atlas.at(7, 6), RED, "unclipped viewport edge");
    assert!(atlas.is([1, 8, 3, 4], RED), "inside the clip");
    assert!(atlas.is([0, 7, 1, 7], ZERO), "left of the clip");
    assert!(atlas.is([4, 7, 2, 7], ZERO), "right of the clip");
    assert!(atlas.is([0, 7, 6, 1], ZERO), "below the clip");
    assert!(atlas.is([0, 12, 6, 2], ZERO), "above the clip");
}
