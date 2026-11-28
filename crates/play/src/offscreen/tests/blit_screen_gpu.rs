//! A material blit whose stage samples its source at the screen position it derives from its clip
//! position, as Old World's ambient occlusion does: it takes the quad as its clip position, maps
//! that to a texture coordinate as `(x + w, y * _ProjectionParams.x + w) / 2`, ignores the quad's
//! texture coordinates, and like every compiled player stage negates its clip Y on the way out.
//! A blit that copies through such a stage keeps its source's rows only when `_ProjectionParams.x`
//! has the sign that matches the engine's row order; without a value every texel samples the
//! middle row. The source is a camera render with only its upper half drawn, so a turned-over or
//! collapsed copy differs from it; every expected texel is the source's own, read back on a real
//! adapter.

use glam::{Quat, Vec3};
use worldrunner_render_program::unity::synthetic::shaders::{no_cull, variant};
use worldrunner_render_program::unity::synthetic::{
    FRAGMENT, PassSpec, SyntheticShader, VERTEX, binding, constant_buffer,
    shader as synthetic_shader, slot, vector_member,
};
use worldrunner_unity_serialized::shader_parameters::{ResourceKind, VariantParameters};
use worldrunner_world_simulation::graphics::{
    OffscreenWork, PropertyValue, RenderTextureId, ShaderProperties, TargetRef, TextureRef,
};
use worldrunner_world_simulation::presentation::Camera;
use worldrunner_world_simulation::{MeshRenderer, World};

use super::gpu::{MESH, Rig, SIDE, shader, vector};
use super::support::{camera, render_texture, renderer_with, world};

const SCREEN_BLIT: &str = "
struct Material { tint: vec4<f32> }
struct View { projection_params: vec4<f32> }
@group(0) @binding(0) var<uniform> material: Material;
@group(0) @binding(1) var<uniform> view: View;
@group(0) @binding(2) var main_tex: texture_2d<f32>;
@group(0) @binding(3) var main_sampler: sampler;
struct VOut { @builtin(position) position: vec4<f32>, @location(0) screen: vec2<f32> }
@vertex fn vs_main(@location(0) position: vec3<f32>, @location(1) uv: vec2<f32>) -> VOut {
    var out: VOut;
    let clip = vec4<f32>(position.xy, 0.0, 1.0);
    out.screen = vec2<f32>(clip.x + clip.w, clip.y * view.projection_params.x + clip.w) * 0.5
        + uv * 0.0;
    out.position = vec4<f32>(clip.x, -clip.y, clip.z, clip.w);
    return out;
}
@fragment fn fs_main(in: VOut) -> @location(0) vec4<f32> {
    return textureSample(main_tex, main_sampler, in.screen) * material.tint;
}";

fn screen_blit_parameters(main: &str) -> VariantParameters {
    VariantParameters {
        constant_buffers: vec![
            constant_buffer("Material", 16, vec![vector_member("_Tint", 0)]),
            constant_buffer("View", 16, vec![vector_member("_ProjectionParams", 0)]),
        ],
        bindings: vec![
            binding(
                "Material",
                slot(0, 0, FRAGMENT),
                ResourceKind::ConstantBuffer,
            ),
            binding("View", slot(0, 1, VERTEX), ResourceKind::ConstantBuffer),
            binding(
                main,
                slot(0, 2, FRAGMENT),
                ResourceKind::Texture {
                    sampler: Some(slot(0, 3, FRAGMENT)),
                    dimension: 4,
                },
            ),
            binding("", slot(0, 3, FRAGMENT), ResourceKind::Sampler { state: 0 }),
        ],
    }
}

/// One blit pass through [`SCREEN_BLIT`]; its source is the texture property `main`.
pub(super) fn screen_blit_passes(main: &str) -> SyntheticShader {
    no_cull(synthetic_shader(
        &[],
        &[PassSpec {
            tags: Vec::new(),
            variants: vec![variant(
                &[],
                SCREEN_BLIT,
                "fs_main",
                screen_blit_parameters(main),
            )],
        }],
    ))
}

/// The camera clears `into` to blue and draws red over the upper half of its view.
fn upper_half(world: &mut World, into: RenderTextureId) {
    let camera = camera(
        world,
        Camera {
            background: [0.0, 0.0, 1.0, 1.0],
            ..Camera::default()
        },
        Vec3::ZERO,
        Quat::IDENTITY,
    );
    let camera_shader = shader(world, "camera");
    let material = world.create_material(camera_shader).unwrap();
    vector(world, material, "_Tint", [1.0, 0.0, 0.0, 1.0]);
    let mut block = ShaderProperties::default();
    block
        .set(PropertyValue::Vector("_Place".into(), [1.0, 0.5, 0.0, 0.5]))
        .unwrap();
    let placed = MeshRenderer {
        material_count: 1,
        slot_materials: vec![Some(material)],
        property_block: Some(block),
        slot_blocks: std::collections::BTreeMap::new(),
        ..MeshRenderer::default()
    };
    renderer_with(world, (0, true), MESH, placed);
    world
        .record_offscreen(OffscreenWork::CameraRender {
            camera,
            target: into,
        })
        .unwrap();
}

/// The rows of `bytes`, first stored row first, as the colour of their first texel.
fn rows(bytes: &[u8]) -> Vec<[u8; 4]> {
    let row = SIDE as usize * 4;
    bytes
        .chunks(row)
        .map(|texels| texels[..4].try_into().unwrap())
        .collect()
}

#[test]
fn a_blit_through_a_stage_that_samples_at_its_screen_position_keeps_the_rows_of_its_source() {
    let mut rig = Rig::new();
    let mut world = world();
    let (source, target) = (
        render_texture(&mut world, [SIDE, SIDE]),
        render_texture(&mut world, [SIDE, SIDE]),
    );
    upper_half(&mut world, source);
    let pass = shader(&mut world, "screen_blit");
    let material = world.create_material(pass).unwrap();
    vector(&mut world, material, "_Tint", [1.0; 4]);
    world
        .record_offscreen(OffscreenWork::Blit {
            source: TextureRef::Render(source),
            target: TargetRef::Render(target),
            material: Some(material),
            pass: 0,
        })
        .unwrap();
    let (adapted, operations, reads) = rig.frame(&mut world, &[source, target]);
    assert!(
        adapted.report.failures.is_empty(),
        "{:?}",
        adapted.report.failures
    );
    rig.run(operations);
    let mut reads = reads.into_iter();
    let drawn = reads.next().unwrap().bytes(&rig.device);
    let copied = reads.next().unwrap().bytes(&rig.device);
    let (source_rows, copy_rows) = (rows(&drawn), rows(&copied));
    assert_ne!(
        source_rows.first(),
        source_rows.last(),
        "the source's first and last rows must differ: {source_rows:?}"
    );
    assert_eq!(
        copy_rows, source_rows,
        "the blit's rows, first stored row first"
    );
    assert_eq!(copied, drawn, "every texel of the blit");
}
