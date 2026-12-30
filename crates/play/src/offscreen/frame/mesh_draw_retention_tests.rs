//! Retained mesh draws: a second adapt of an unchanged snapshot through one `FrameStorage`
//! returns the same `Arc<DrawList>` for each mesh draw, with equal reports, and each input
//! change produces a new list equal to what a cold adapt makes.

use std::sync::Arc;

use glam::{Mat4, Vec3};
use worldrunner_render_program::unity::offscreen::frame::Record;
use worldrunner_world_simulation::World;
use worldrunner_world_simulation::graphics::{
    DrawBatch, GraphicsSnapshot, MaterialId as WorldMaterialId, OffscreenWork, PropertyValue,
    RenderTextureId, ShaderProperties, TargetRef, WorldLight,
};
use worldrunner_world_simulation::presentation::{LightKind, LightSettings};

use super::super::ids;
use super::super::tests::support::{available, material, render_texture, shader, snapshot, world};
use super::{Adapted, FrameStorage, Settings, adapt_retained};

const MESH: u64 = 42;

fn scene_world() -> (World, RenderTextureId) {
    let mut world = world();
    let drawn = render_texture(&mut world, [8, 8]);
    world
        .record_offscreen(OffscreenWork::SetRenderTarget {
            color: vec![TargetRef::Render(drawn)],
            depth: None,
            mip: 0,
            face: -1,
            slice: -1,
        })
        .unwrap();
    world
        .record_offscreen(OffscreenWork::SetViewProjection {
            view: Mat4::IDENTITY.to_cols_array(),
            projection: Mat4::IDENTITY.to_cols_array(),
        })
        .unwrap();
    (world, drawn)
}

fn draw(
    world: &mut World,
    matrix: Mat4,
    material: WorldMaterialId,
    selection: (u32, i32),
    block: Option<ShaderProperties>,
    instances: u32,
) {
    world
        .record_offscreen(OffscreenWork::DrawMesh {
            mesh: MESH,
            matrix: matrix.to_cols_array(),
            material,
            submesh: selection.0,
            pass: selection.1,
            block: block.map(Box::new),
            instances,
        })
        .unwrap();
}

fn basic_snapshot() -> (GraphicsSnapshot, WorldMaterialId) {
    let (mut world, _) = scene_world();
    let shader = shader(&mut world, "meshdraw");
    let material = material(&mut world, shader);
    draw(&mut world, Mat4::IDENTITY, material, (0, 0), None, 1);
    (snapshot(&mut world), material)
}

fn adapt(current: &GraphicsSnapshot, storage: &mut FrameStorage) -> Adapted {
    let mut avail = available(current, 1, &[]);
    avail.meshes.insert(MESH);
    avail.sub_meshes.insert(MESH, vec![6]);
    adapt_retained(
        current.into(),
        (&avail).into(),
        &Settings::default(),
        (false, None),
        storage,
        None,
    )
}

fn draw_lists(
    adapted: &Adapted,
) -> Vec<Arc<worldrunner_render_program::unity::offscreen::frame::DrawList>> {
    adapted
        .frame
        .records
        .iter()
        .filter_map(|record| match record {
            Record::Draws(list) => Some(Arc::clone(list)),
            _ => None,
        })
        .collect()
}

/// Adapts `current` through `storage` and checks the frame against a cold adapt, then recycles.
fn step(storage: &mut FrameStorage, current: &GraphicsSnapshot) -> Adapted {
    let retained = adapt(current, storage);
    let cold = adapt(current, &mut FrameStorage::uncached());
    assert_eq!(retained.frame, cold.frame);
    let cloned = Adapted {
        frame: retained.frame.clone(),
        report: retained.report.clone(),
        placements: Vec::new(),
        authored_producer: None,
        record_ordinals: None,
        ui_error: None,
    };
    storage.recycle(retained.frame, retained.placements);
    cloned
}

/// A snapshot whose work is `works`, recorded over the basic scene with `material`.
fn with_work(
    works: impl FnOnce(&mut World, WorldMaterialId),
) -> (GraphicsSnapshot, WorldMaterialId) {
    let (mut world, _) = scene_world();
    let shader = shader(&mut world, "meshdraw");
    let material = material(&mut world, shader);
    works(&mut world, material);
    (snapshot(&mut world), material)
}

#[test]
fn two_adapts_of_one_snapshot_share_mesh_draw_arc_and_report() {
    let (current, _) = basic_snapshot();
    let mut storage = FrameStorage::default();
    step(&mut storage, &current);
    let first = adapt(&current, &mut storage);
    // Hold the first list's Arc alive so the allocator cannot hand its address
    // to a fresh build; only a real retention hit shares the pointer.
    let first_arc = draw_lists(&first).into_iter().next().unwrap();
    let first_report = first.report.clone();
    storage.recycle(first.frame, first.placements);
    let second = adapt(&current, &mut storage);
    assert!(
        Arc::ptr_eq(&first_arc, &draw_lists(&second)[0]),
        "second adapt must reuse the mesh-draw Arc<DrawList>"
    );
    assert_eq!(second.report, first_report);
    storage.recycle(second.frame, second.placements);
}

#[test]
fn repeated_mesh_draws_each_keep_their_list_arc() {
    let (current, _) = with_work(|world, material| {
        draw(world, Mat4::IDENTITY, material, (0, 0), None, 1);
        draw(
            world,
            Mat4::from_translation(Vec3::X),
            material,
            (0, 0),
            None,
            1,
        );
    });
    let mut storage = FrameStorage::default();
    let first = adapt(&current, &mut storage);
    let first_lists = draw_lists(&first);
    storage.recycle(first.frame, first.placements);
    let second = adapt(&current, &mut storage);
    let second_lists = draw_lists(&second);
    assert_eq!(first_lists.len(), second_lists.len());
    assert!(
        first_lists
            .iter()
            .zip(second_lists)
            .all(|(a, b)| Arc::ptr_eq(a, &b))
    );
    storage.recycle(second.frame, second.placements);
}

fn payload_block(value: f32) -> ShaderProperties {
    let mut block = ShaderProperties::default();
    block
        .set(PropertyValue::VectorArray(
            "_Payload".into(),
            vec![[value; 4]; 512],
        ))
        .unwrap();
    block
}

fn payload_snapshot() -> GraphicsSnapshot {
    with_work(|world, material| {
        for value in [1.0, 2.0] {
            draw(
                world,
                Mat4::IDENTITY,
                material,
                (0, 0),
                Some(payload_block(value)),
                1,
            );
        }
    })
    .0
}

#[test]
fn unused_mesh_draw_slots_release_payload_after_shrink_and_empty_frames() {
    use worldrunner_render_program::properties::PropertyValue as MappedValue;

    let mut current = payload_snapshot();
    let mut storage = FrameStorage::default();
    let head = ids::mesh_draw_renderer(0);
    let tail = ids::mesh_draw_renderer(1);
    let live = step(&mut storage, &current);
    let removed = Arc::downgrade(&live.frame.renderers[&tail].block);
    assert!(matches!(
        current.work.make_mut().pop(),
        Some(OffscreenWork::DrawMesh { .. })
    ));
    let short = step(&mut storage, &current);
    assert!(!short.frame.renderers.contains_key(&tail));
    assert_eq!(
        live.frame.renderers[&tail].block.values.get("_Payload"),
        Some(&MappedValue::VectorArray(vec![[2.0; 4]; 512]))
    );
    let reused = Arc::ptr_eq(
        &live.frame.renderers[&head].block,
        &short.frame.renderers[&head].block,
    );
    drop(live);
    let after_shrink = removed.strong_count();

    let remaining = Arc::downgrade(&short.frame.renderers[&head].block);
    let work = current.work.make_mut().pop().unwrap();
    let empty = step(&mut storage, &current);
    assert!(draw_lists(&empty).is_empty());
    assert!(!empty.frame.renderers.contains_key(&head));
    assert_eq!(
        short.frame.renderers[&head].block.values.get("_Payload"),
        Some(&MappedValue::VectorArray(vec![[1.0; 4]; 512]))
    );
    drop(short);
    let after_empty = (remaining.strong_count(), removed.strong_count());

    current.work.make_mut().push(work);
    let restored = step(&mut storage, &current);
    let warm = step(&mut storage, &current);
    assert!(Arc::ptr_eq(
        &restored.frame.renderers[&head].block,
        &warm.frame.renderers[&head].block
    ));
    assert!(Arc::ptr_eq(
        &draw_lists(&restored)[0],
        &draw_lists(&warm)[0]
    ));
    assert_eq!(
        (reused, after_shrink, after_empty),
        (true, 0, (0, 0)),
        "active block reuse, removed owners after shrink, head and tail owners after empty"
    );
}

#[test]
fn moved_matrix_returns_new_list_equal_to_cold() {
    let (current, _) = basic_snapshot();
    let mut storage = FrameStorage::default();
    step(&mut storage, &current);
    let mut changed = current.clone();
    if let Some(OffscreenWork::DrawMesh { matrix, .. }) = changed
        .work
        .make_mut()
        .iter_mut()
        .find(|work| matches!(work, OffscreenWork::DrawMesh { .. }))
    {
        *matrix = Mat4::from_translation(Vec3::X).to_cols_array();
    } else {
        panic!("no DrawMesh work");
    }
    let adapted = step(&mut storage, &changed);
    let cold = adapt(&changed, &mut FrameStorage::uncached());
    assert_eq!(adapted.frame, cold.frame);
}

#[test]
fn changed_block_value_returns_new_list_equal_to_cold() {
    let (current, material) = with_work(|world, material| {
        let mut block = ShaderProperties::default();
        block
            .set(PropertyValue::Float("_Amount".into(), 1.0))
            .unwrap();
        draw(world, Mat4::IDENTITY, material, (0, 0), Some(block), 1);
    });
    let mut storage = FrameStorage::default();
    step(&mut storage, &current);
    let mut changed = current.clone();
    if let Some(OffscreenWork::DrawMesh { block: Some(b), .. }) = changed
        .work
        .make_mut()
        .iter_mut()
        .find(|work| matches!(work, OffscreenWork::DrawMesh { block: Some(_), .. }))
    {
        b.set(PropertyValue::Float("_Amount".into(), 2.0)).unwrap();
    } else {
        panic!("no DrawMesh with block");
    }
    let adapted = step(&mut storage, &changed);
    let cold = adapt(&changed, &mut FrameStorage::uncached());
    assert_eq!(adapted.frame, cold.frame);
    let _ = material;
}

#[test]
fn changed_instance_count_returns_new_list_equal_to_cold() {
    let (current, _) = basic_snapshot();
    let mut storage = FrameStorage::default();
    step(&mut storage, &current);
    let mut changed = current.clone();
    if let Some(OffscreenWork::DrawMesh { instances, .. }) = changed
        .work
        .make_mut()
        .iter_mut()
        .find(|work| matches!(work, OffscreenWork::DrawMesh { .. }))
    {
        *instances = 3;
    } else {
        panic!("no DrawMesh work");
    }
    let adapted = step(&mut storage, &changed);
    let cold = adapt(&changed, &mut FrameStorage::uncached());
    assert_eq!(adapted.frame, cold.frame);
}

#[test]
fn changed_batch_window_returns_new_list_equal_to_cold() {
    let (current, _mat) = with_work(|world, material| {
        let buffer = world.create_compute_buffer(64, 4, 0).unwrap();
        let batch = DrawBatch {
            buffer,
            offset: 0,
            size: 64,
            metadata: Vec::new().into(),
            visible: vec![0],
            pass_tags: Vec::new().into(),
            layer: 0,
            list: 0,
            split_visibility_mask: 1,
            flags: 0,
        };
        world
            .record_offscreen(OffscreenWork::DrawMeshBatch {
                mesh: MESH,
                material,
                submesh: 0,
                pass: 0,
                batch,
            })
            .unwrap();
    });
    let mut storage = FrameStorage::default();
    step(&mut storage, &current);
    let mut changed = current.clone();
    if let Some(OffscreenWork::DrawMeshBatch { batch, .. }) = changed
        .work
        .make_mut()
        .iter_mut()
        .find(|work| matches!(work, OffscreenWork::DrawMeshBatch { .. }))
    {
        batch.size = 128;
    } else {
        panic!("no DrawMeshBatch work");
    }
    let adapted = step(&mut storage, &changed);
    let cold = adapt(&changed, &mut FrameStorage::uncached());
    assert_eq!(adapted.frame, cold.frame);
}

#[test]
fn changed_material_generation_returns_new_list_equal_to_cold() {
    let (current, material) = basic_snapshot();
    let mut storage = FrameStorage::default();
    step(&mut storage, &current);
    let mut changed = current.clone();
    {
        let entry = changed.materials.make_mut().get_mut(&material).unwrap();
        let mut material = (**entry).clone();
        material.generation += 1;
        *entry = std::sync::Arc::new(material);
    }
    let adapted = step(&mut storage, &changed);
    let cold = adapt(&changed, &mut FrameStorage::uncached());
    assert_eq!(adapted.frame, cold.frame);
}

#[test]
fn changed_view_value_returns_new_list_equal_to_cold() {
    let (current, _) = basic_snapshot();
    let mut storage = FrameStorage::default();
    step(&mut storage, &current);
    let mut changed = current.clone();
    if let Some(OffscreenWork::SetViewProjection { view, .. }) = changed
        .work
        .make_mut()
        .iter_mut()
        .find(|work| matches!(work, OffscreenWork::SetViewProjection { .. }))
    {
        *view = Mat4::from_translation(Vec3::X).to_cols_array();
    } else {
        panic!("no SetViewProjection work");
    }
    let adapted = step(&mut storage, &changed);
    let cold = adapt(&changed, &mut FrameStorage::uncached());
    assert_eq!(adapted.frame, cold.frame);
}

#[test]
fn draw_inserted_before_others_shifts_ordinals_and_matches_cold() {
    let (mut world, _) = scene_world();
    let shader = shader(&mut world, "meshdraw");
    let material = material(&mut world, shader);
    draw(&mut world, Mat4::IDENTITY, material, (0, 0), None, 1);
    draw(
        &mut world,
        Mat4::from_translation(Vec3::X),
        material,
        (0, 0),
        None,
        1,
    );
    let current = snapshot(&mut world);
    let mut storage = FrameStorage::default();
    step(&mut storage, &current);
    let mut changed = current.clone();
    let position = changed
        .work
        .iter()
        .position(|work| matches!(work, OffscreenWork::DrawMesh { .. }))
        .expect("first DrawMesh");
    changed.work.make_mut().insert(
        position,
        OffscreenWork::DrawMesh {
            mesh: MESH,
            matrix: Mat4::from_translation(Vec3::new(2.0, 0.0, 0.0)).to_cols_array(),
            material,
            submesh: 0,
            pass: 0,
            block: None,
            instances: 1,
        },
    );
    let adapted = step(&mut storage, &changed);
    let cold = adapt(&changed, &mut FrameStorage::uncached());
    assert_eq!(adapted.frame, cold.frame);
    assert_eq!(draw_lists(&adapted).len(), 3);
}

/// The revision the frame gives mesh draw `number`'s renderer.
fn mesh_draw_revision(adapted: &Adapted, number: u64) -> u64 {
    adapted.frame.renderers[&ids::mesh_draw_renderer(number)].revision
}

/// A mesh draw's per-draw values carry the frame's light answer, which no input of the draw
/// itself names. When the main light appears, the draw keeps its matrix, block and list inputs,
/// but its per-draw layer changes, so its renderer must take a new revision: the build skips
/// comparing the per-draw values of a renderer whose revision it has seen.
#[test]
fn a_changed_light_answer_gives_the_mesh_draw_renderer_a_new_revision() {
    let (unlit, _) = basic_snapshot();
    let mut lit = unlit.clone();
    lit.lights.make_mut().push(WorldLight {
        settings: LightSettings {
            kind: LightKind::Directional,
            culling_mask: u32::MAX,
            rendering_layer_mask: u32::MAX,
            ..LightSettings::default()
        },
        world_matrix: Mat4::IDENTITY.to_cols_array(),
    });
    let mut storage = FrameStorage::default();
    let before = step(&mut storage, &unlit);
    let again = step(&mut storage, &unlit);
    assert_eq!(
        mesh_draw_revision(&before, 0),
        mesh_draw_revision(&again, 0),
        "an unchanged mesh draw keeps its revision"
    );
    let after = step(&mut storage, &lit);
    let renderer = ids::mesh_draw_renderer(0);
    assert_ne!(
        before.frame.renderers[&renderer].per_draw, after.frame.renderers[&renderer].per_draw,
        "the light answer reaches the per-draw values"
    );
    assert_ne!(
        mesh_draw_revision(&before, 0),
        mesh_draw_revision(&after, 0),
        "a mesh draw whose per-draw values changed must not keep its revision"
    );
}

#[test]
fn signed_zero_block_after_draw_disappears_matches_cold_mapping_bits() {
    fn amount_bits(adapted: &Adapted) -> Vec<u32> {
        use worldrunner_render_program::properties::PropertyValue as MappedValue;

        draw_lists(adapted)
            .iter()
            .map(|list| {
                assert_eq!(list.draws.len(), 1);
                let renderer = &adapted.frame.renderers[&list.draws[0].renderer];
                match renderer.block.values.get("_Amount") {
                    Some(MappedValue::Float(value)) => value.to_bits(),
                    other => panic!("expected a float on the draw, got {other:?}"),
                }
            })
            .collect()
    }

    let (current, _) = with_work(|world, material| {
        for amount in [0.0, -0.0] {
            let mut block = ShaderProperties::default();
            block
                .set(PropertyValue::Float("_Amount".into(), amount))
                .unwrap();
            draw(world, Mat4::IDENTITY, material, (0, 0), Some(block), 1);
        }
    });
    let mut storage = FrameStorage::default();
    let initial = adapt(&current, &mut storage);
    let expected = [0.0_f32.to_bits(), (-0.0_f32).to_bits()];
    assert_eq!(amount_bits(&initial), expected);
    let held = draw_lists(&initial);
    storage.recycle(initial.frame, initial.placements);

    let warm = adapt(&current, &mut storage);
    assert_eq!(amount_bits(&warm), expected);
    for (old, new) in held.iter().zip(draw_lists(&warm)) {
        assert!(Arc::ptr_eq(old, &new));
    }
    storage.recycle(warm.frame, warm.placements);

    // The second draw takes the first draw's ordinal. Only the sign bit differs.
    let mut shifted = current.clone();
    let first = shifted
        .work
        .iter()
        .position(|work| matches!(work, OffscreenWork::DrawMesh { .. }))
        .expect("first mesh draw");
    shifted.work.make_mut().remove(first);
    let cold = adapt(&shifted, &mut FrameStorage::uncached());
    let cold_bits = amount_bits(&cold);
    assert_eq!(cold_bits, [(-0.0_f32).to_bits()]);
    let recycled = adapt(&shifted, &mut storage);
    assert_eq!(amount_bits(&recycled), cold_bits);
}
