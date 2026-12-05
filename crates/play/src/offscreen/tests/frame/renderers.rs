//! Renderer mapping and exclusions in a camera frame.

use super::super::super::frame::RendererSkip;
use super::super::support::{renderer, renderer_with};
use super::*;
use worldrunner_render_program::ids::{MeshId, RendererId};
use worldrunner_world_simulation::MeshRenderer;

struct Drawn {
    snapshot: worldrunner_world_simulation::graphics::GraphicsSnapshot,
}

/// A camera that sees layers 1 and 2 and three renderers: one on layer 1 with a property block
/// and a render queue of its own, one on layer 3, which the camera does not see, and one on layer
/// 2 whose first slot has no material.
fn scene() -> (
    Drawn,
    Vec<worldrunner_world_simulation::graphics::MaterialId>,
) {
    let mut world = world();
    let target = render_texture(&mut world, [8, 8]);
    let camera = camera(
        &mut world,
        Camera {
            culling_mask: 0b110,
            ..Camera::default()
        },
        Vec3::ZERO,
        Quat::IDENTITY,
    );
    let shader = shader(&mut world, "Draw");
    let (first, second) = (material(&mut world, shader), material(&mut world, shader));
    let mut block = ShaderProperties::default();
    block
        .set(WorldValue::Vector("_Tint".into(), [0.0, 1.0, 0.0, 1.0]))
        .unwrap();
    let with_block = MeshRenderer {
        material_count: 3,
        slot_materials: vec![Some(first), Some(second), None],
        property_block: Some(block),
        slot_blocks: std::collections::BTreeMap::new(),
        render_queue: Some(2600),
        ..MeshRenderer::default()
    };
    renderer_with(&mut world, (1, true), MESH, with_block);
    renderer(&mut world, 3, MESH + 1, vec![Some(first)]);
    renderer(&mut world, 2, MESH + 2, vec![None, Some(first)]);
    draw(&mut world, camera, target);
    (
        Drawn {
            snapshot: snapshot(&mut world),
        },
        vec![first, second],
    )
}

#[test]
fn a_renderer_carries_its_mesh_slots_layer_block_and_per_draw_values() {
    let (scene, materials) = scene();
    let adapted = adapt(
        &scene.snapshot,
        &available(&scene.snapshot, 1, &[]),
        &settings(),
    );
    let renderer = &adapted.frame.renderers[&RendererId(0)];
    assert_eq!(renderer.mesh, MeshId(MESH));
    assert_eq!(renderer.layer, 1);
    assert_eq!(
        renderer.materials.len(),
        2,
        "the slot after the last drawn one is not listed"
    );
    assert_eq!(
        renderer.block.values.get("_Tint"),
        Some(&PropertyValue::Vector([0.0, 1.0, 0.0, 1.0]))
    );
    assert!(
        renderer
            .per_draw
            .values
            .get("unity_ObjectToWorld")
            .is_some()
    );
    // The renderer's own queue is on its materials, not on the plain ones.
    let queues: Vec<_> = renderer
        .materials
        .iter()
        .map(|id| adapted.frame.materials[id].render_queue)
        .collect();
    assert_eq!(queues, [2600, 2600]);
    assert!(
        renderer
            .materials
            .iter()
            .all(|id| !materials.iter().any(|plain| *id == ids::material(*plain)))
    );
}

#[test]
fn renderers_the_cameras_do_not_see_are_not_in_the_frame_and_a_gap_before_a_slot_is_named() {
    let (scene, _) = scene();
    let adapted = adapt(
        &scene.snapshot,
        &available(&scene.snapshot, 1, &[]),
        &settings(),
    );
    let listed: Vec<_> = adapted.frame.renderers.keys().copied().collect();
    assert_eq!(
        listed,
        [RendererId(0)],
        "layer 3 is outside the mask and layer 2 has a gap"
    );
    assert_eq!(
        adapted
            .report
            .renderers_skipped
            .iter()
            .map(|(k, n)| (*k, *n))
            .collect::<Vec<_>>(),
        [(RendererSkip::EmptySlot, 1)]
    );
}

#[test]
fn a_renderer_whose_mesh_the_host_does_not_have_is_skipped() {
    let (scene, _) = scene();
    let mut offered = available(&scene.snapshot, 1, &[]);
    offered.meshes.clear();
    let adapted = adapt(&scene.snapshot, &offered, &settings());
    assert!(adapted.frame.renderers.is_empty());
    assert_eq!(
        adapted
            .report
            .renderers_skipped
            .get(&RendererSkip::MeshUnavailable),
        Some(&2)
    );
}

#[test]
fn a_renderer_with_no_material_at_all_is_skipped() {
    let mut world = world();
    let target = render_texture(&mut world, [8, 8]);
    let camera = camera(&mut world, Camera::default(), Vec3::ZERO, Quat::IDENTITY);
    renderer(&mut world, 0, MESH, vec![None, None]);
    draw(&mut world, camera, target);
    let snapshot = snapshot(&mut world);
    let adapted = adapt(&snapshot, &available(&snapshot, 1, &[]), &settings());
    assert_eq!(
        adapted
            .report
            .renderers_skipped
            .get(&RendererSkip::NoMaterial),
        Some(&1)
    );
}

#[test]
fn a_renderer_whose_only_material_has_no_shader_is_skipped_for_the_shader_not_for_no_material() {
    let mut world = world();
    let target = render_texture(&mut world, [8, 8]);
    let camera = camera(&mut world, Camera::default(), Vec3::ZERO, Quat::IDENTITY);
    let shader = shader(&mut world, "Draw");
    let broken = material(&mut world, shader);
    renderer(&mut world, 0, MESH, vec![Some(broken)]);
    renderer(&mut world, 0, MESH + 1, vec![None]);
    draw(&mut world, camera, target);
    let snapshot = snapshot(&mut world);
    let mut offered = available(&snapshot, 1, &[]);
    offered.shaders.clear();
    let adapted = adapt(&snapshot, &offered, &settings());
    assert!(adapted.frame.renderers.is_empty());
    assert_eq!(
        adapted
            .report
            .renderers_skipped
            .iter()
            .map(|(k, n)| (*k, *n))
            .collect::<Vec<_>>(),
        [
            (RendererSkip::NoMaterial, 1),
            (RendererSkip::ShaderUnavailable, 1)
        ]
    );
}
