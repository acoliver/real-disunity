//! A material blit keeps the rows of its source, through each way a compiled player stage places
//! the blit quad: by `unity_ObjectToWorld` and `unity_MatrixVP`, or by taking the quad's position
//! as its clip position. Both stages negate clip Y, as every compiled player stage does. A blit
//! that turns its picture over makes a chain of blits alternate orientation, and a pass that
//! samples several of them at one texture coordinate then sees them agree only on the middle row.
//! The source is a camera render with only its upper half drawn, so a turned-over copy differs
//! from it; every expected texel is the source's own, read back on a real adapter.

use glam::{Quat, Vec3};
use worldrunner_world_simulation::graphics::{
    OffscreenWork, PropertyValue, RenderTextureId, ShaderProperties, TargetRef, TextureRef,
};
use worldrunner_world_simulation::presentation::Camera;
use worldrunner_world_simulation::{MeshRenderer, World};

use super::gpu::{MESH, Rig, SIDE, shader, vector};
use super::support::{camera, render_texture, renderer_with, world};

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

/// The texels of the source and of its blit through the pass of `blit_shader`, rows as stored.
fn blit_through(blit_shader: &str) -> (Vec<u8>, Vec<u8>) {
    let mut rig = Rig::new();
    let mut world = world();
    let (source, target) = (
        render_texture(&mut world, [SIDE, SIDE]),
        render_texture(&mut world, [SIDE, SIDE]),
    );
    upper_half(&mut world, source);
    let pass = shader(&mut world, blit_shader);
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
    (drawn, copied)
}

/// The rows of `bytes`, first stored row first, as the colour of their first texel.
fn rows(bytes: &[u8]) -> Vec<[u8; 4]> {
    let row = SIDE as usize * 4;
    bytes
        .chunks(row)
        .map(|texels| texels[..4].try_into().unwrap())
        .collect()
}

fn assert_rows_kept(blit_shader: &str) {
    let (source, copy) = blit_through(blit_shader);
    let (source_rows, copy_rows) = (rows(&source), rows(&copy));
    assert_ne!(
        source_rows.first(),
        source_rows.last(),
        "the source's first and last rows must differ: {source_rows:?}"
    );
    assert_eq!(
        copy_rows, source_rows,
        "{blit_shader}: the blit's rows, first stored row first"
    );
    assert_eq!(copy, source, "{blit_shader}: every texel of the blit");
}

#[test]
fn a_blit_through_a_stage_that_places_its_quad_by_the_matrices_keeps_the_rows_of_its_source() {
    assert_rows_kept("player_placed_blit");
}

#[test]
fn a_blit_through_a_stage_that_takes_its_quad_as_the_clip_position_keeps_the_rows_of_its_source() {
    assert_rows_kept("player_clip_blit");
}
