//! Compute buffer contents are shared with the world and between snapshots, never copied per take.
//! A write copies the one buffer it changes, at the write, and leaves every snapshot already taken
//! as it was.
use super::*;
use crate::graphics::{ComputeKernel, DrawBatch, ShaderSource};

const LEN: usize = 1024;
const MESH: u64 = 1 << 41;

struct Buffers {
    bound: ComputeBufferId,
    dispatch: ComputeBufferId,
    batch: ComputeBufferId,
    shader: ComputeShaderId,
}

fn filled(world: &mut World, byte: u8) -> ComputeBufferId {
    let id = world.create_compute_buffer(256, 4, 0).unwrap();
    world.set_compute_buffer_data(id, 0, &[byte; LEN]).unwrap();
    id
}

/// A drawn renderer whose material binds one buffer, a compute shader that writes another and a
/// third that a batch draw reads, each of 1 KiB.
fn scene_with_buffers() -> (Scene, Buffers) {
    let mut scene = Scene::new();
    let drawn = object(&mut scene.world);
    renderer(&mut scene.world, drawn, scene.material);
    let bound = filled(&mut scene.world, 1);
    let dispatch = filled(&mut scene.world, 2);
    let batch = filled(&mut scene.world, 3);
    scene
        .world
        .set_material_buffer(scene.material, "_Cells".into(), Some(bound))
        .unwrap();
    let shader = scene
        .world
        .create_compute_shader(WorldComputeShader {
            name: "Compute".into(),
            source: ShaderSource {
                file: "test.assets".into(),
                path_id: 1,
            },
            kernels: vec![ComputeKernel {
                name: "Main".into(),
                thread_group_size: Some([1, 1, 1]),
            }],
            generation: 0,
        })
        .unwrap();
    scene
        .world
        .bind_compute_buffer(shader, 0, "_Output".into(), dispatch)
        .unwrap();
    let buffers = Buffers {
        bound,
        dispatch,
        batch,
        shader,
    };
    (scene, buffers)
}

fn record_batch(scene: &mut Scene, buffer: ComputeBufferId) {
    scene
        .world
        .record_offscreen(OffscreenWork::DrawMeshBatch {
            mesh: MESH,
            material: scene.material,
            submesh: 0,
            pass: 0,
            batch: DrawBatch {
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
            },
        })
        .unwrap();
}

fn queue_all(scene: &mut Scene, buffers: &Buffers) {
    scene.queue();
    scene
        .world
        .dispatch_compute(buffers.shader, 0, [1, 1, 1])
        .unwrap();
    record_batch(scene, buffers.batch);
}

fn frame(scene: &mut Scene, buffers: &Buffers) -> GraphicsSnapshot {
    queue_all(scene, buffers);
    take(&mut scene.world)
}

/// Whether the snapshot reads the very bytes the world holds, which means nothing copied them.
fn shares_with_world(world: &World, snapshot: &GraphicsSnapshot, id: ComputeBufferId) -> bool {
    snapshot.compute_buffers[&id].contents.as_ptr()
        == world.compute_buffer(id).unwrap().contents.as_ptr()
}

fn shares_between(a: &GraphicsSnapshot, b: &GraphicsSnapshot, id: ComputeBufferId) -> bool {
    a.compute_buffers[&id].contents.as_ptr() == b.compute_buffers[&id].contents.as_ptr()
}

fn cloned_bytes(world: &mut World) -> u64 {
    world
        .take_graphics_measurements()
        .unwrap()
        .cbuf_bytes_cloned
}

fn all(buffers: &Buffers) -> [ComputeBufferId; 3] {
    [buffers.bound, buffers.dispatch, buffers.batch]
}

#[test]
fn every_buffer_a_frame_reaches_is_the_worlds_own_bytes_and_costs_no_copy() {
    let (mut scene, buffers) = scene_with_buffers();
    scene.world.enable_graphics_measurements();
    let first = frame(&mut scene, &buffers);

    for (id, byte) in all(&buffers).into_iter().zip(1_u8..) {
        assert_eq!(
            first.compute_buffers[&id].contents[..],
            [byte; LEN],
            "{id:?}"
        );
        assert!(shares_with_world(&scene.world, &first, id), "{id:?}");
    }
    assert_eq!(cloned_bytes(&mut scene.world), 0);
}

#[test]
fn a_steady_frame_hands_out_the_table_it_handed_out_before() {
    let (mut scene, buffers) = scene_with_buffers();
    let first = frame(&mut scene, &buffers);
    scene.world.enable_graphics_measurements();
    let steady = frame(&mut scene, &buffers);

    assert!(first.compute_buffers.ptr_eq(&steady.compute_buffers));
    assert!(first.compute_shaders.ptr_eq(&steady.compute_shaders));
    assert_eq!(cloned_bytes(&mut scene.world), 0);
}

#[test]
fn a_write_copies_the_written_buffer_once_and_leaves_held_snapshots_frozen() {
    let (mut scene, buffers) = scene_with_buffers();
    let first = frame(&mut scene, &buffers);
    scene.world.enable_graphics_measurements();
    scene
        .world
        .set_compute_buffer_data(buffers.dispatch, 0, &[9; 4])
        .unwrap();
    let second = frame(&mut scene, &buffers);

    assert_eq!(
        first.compute_buffers[&buffers.dispatch].contents[..4],
        [2; 4]
    );
    assert_eq!(
        second.compute_buffers[&buffers.dispatch].contents[..4],
        [9; 4]
    );
    assert_eq!(second.compute_buffers[&buffers.dispatch].generation, 3);
    assert_eq!(first.compute_buffers[&buffers.dispatch].generation, 2);
    assert!(shares_with_world(&scene.world, &second, buffers.dispatch));
    for id in [buffers.bound, buffers.batch] {
        assert!(shares_between(&first, &second, id), "{id:?}");
    }
    assert_eq!(
        cloned_bytes(&mut scene.world),
        LEN as u64,
        "one buffer, once"
    );

    let third = frame(&mut scene, &buffers);
    assert!(second.compute_buffers.ptr_eq(&third.compute_buffers));
    assert_eq!(cloned_bytes(&mut scene.world), 0);
}

#[test]
fn a_write_the_snapshots_do_not_hold_is_not_a_copy() {
    let (mut scene, _buffers) = scene_with_buffers();
    let spare = filled(&mut scene.world, 4);
    scene.world.enable_graphics_measurements();
    scene
        .world
        .set_compute_buffer_data(spare, 0, &[5; 4])
        .unwrap();
    assert_eq!(cloned_bytes(&mut scene.world), 0);
}

#[test]
fn a_destroyed_buffer_leaves_the_next_take_and_not_the_one_already_held() {
    let (mut scene, buffers) = scene_with_buffers();
    let first = frame(&mut scene, &buffers);
    scene.world.destroy_compute_buffer(buffers.bound).unwrap();
    scene
        .world
        .destroy_compute_buffer(buffers.dispatch)
        .unwrap();
    let replacement = filled(&mut scene.world, 7);
    scene
        .world
        .bind_compute_buffer(buffers.shader, 0, "_Output".into(), replacement)
        .unwrap();
    let second = frame(&mut scene, &buffers);

    assert_ne!(replacement, buffers.dispatch);
    assert!(!second.compute_buffers.contains_key(&buffers.bound));
    assert!(!second.compute_buffers.contains_key(&buffers.dispatch));
    assert_eq!(second.compute_buffers[&replacement].contents[..], [7; LEN]);
    assert!(shares_with_world(&scene.world, &second, replacement));
    assert!(shares_between(&first, &second, buffers.batch));
    assert_eq!(
        second.materials[&scene.material].buffers,
        [("_Cells".to_owned(), buffers.bound)],
        "the material keeps the binding for the host to skip"
    );
    assert_eq!(first.compute_buffers[&buffers.bound].contents[..], [1; LEN]);
    assert_eq!(
        first.compute_buffers[&buffers.dispatch].contents[..],
        [2; LEN]
    );
    assert!(!first.compute_buffers.contains_key(&replacement));
}

#[test]
fn a_buffer_named_only_by_ui_adds_to_a_take_without_copying_the_others() {
    let (mut scene, buffers) = scene_with_buffers();
    let ui_shader = scene
        .world
        .create_shader(WorldShader {
            name: "Ui".into(),
            source: None,
        })
        .unwrap();
    let panel = scene.world.create_material(ui_shader).unwrap();
    let cells = filled(&mut scene.world, 6);
    scene
        .world
        .set_material_buffer(panel, "_Cells".into(), Some(cells))
        .unwrap();
    let plain = frame(&mut scene, &buffers);
    scene.world.enable_graphics_measurements();
    queue_all(&mut scene, &buffers);
    let typed = GraphicsSnapshot::take_with_materials(&mut scene.world, [panel]).unwrap();

    assert!(!plain.compute_buffers.contains_key(&cells));
    assert_eq!(typed.compute_buffers[&cells].contents[..], [6; LEN]);
    assert!(shares_with_world(&scene.world, &typed, cells));
    for id in all(&buffers) {
        assert!(shares_with_world(&scene.world, &typed, id), "{id:?}");
        assert!(shares_between(&plain, &typed, id), "{id:?}");
    }
    assert_eq!(cloned_bytes(&mut scene.world), 0);
}

#[test]
fn a_buffer_only_an_earlier_state_of_a_material_bound_is_shared_not_copied() {
    let (mut scene, buffers) = scene_with_buffers();
    let shader = scene
        .world
        .create_shader(WorldShader {
            name: "Early".into(),
            source: None,
        })
        .unwrap();
    let early = scene.world.create_material(shader).unwrap();
    let only = filled(&mut scene.world, 8);
    scene
        .world
        .set_material_buffer(early, "_Cells".into(), Some(only))
        .unwrap();
    frame(&mut scene, &buffers);
    scene.world.enable_graphics_measurements();
    queue_all(&mut scene, &buffers);
    scene
        .world
        .record_offscreen(OffscreenWork::Blit {
            source: TextureRef::Render(scene.target),
            target: TargetRef::Render(scene.target),
            material: Some(early),
            pass: -1,
        })
        .unwrap();
    scene
        .world
        .edit_material(
            early,
            MaterialEdit::Property(PropertyValue::Float("_Strength".into(), 2.0)),
        )
        .unwrap();
    let taken = take(&mut scene.world);

    assert_eq!(taken.compute_buffers[&only].contents[..], [8; LEN]);
    for id in [only, buffers.bound, buffers.dispatch, buffers.batch] {
        assert!(shares_with_world(&scene.world, &taken, id), "{id:?}");
    }
    assert_eq!(cloned_bytes(&mut scene.world), 0);
}

#[test]
fn an_indirect_draw_snapshots_the_buffer_that_holds_its_args() {
    let (mut scene, _buffers) = scene_with_buffers();
    let args = filled(&mut scene.world, 7);
    scene.queue();
    scene
        .world
        .record_offscreen(OffscreenWork::DrawMeshIndirect {
            mesh: MESH,
            matrix: [0.0; 16],
            material: scene.material,
            submesh: 0,
            pass: 0,
            block: None,
            args,
            offset: 20,
        })
        .unwrap();
    let snapshot = take(&mut scene.world);

    assert_eq!(snapshot.compute_buffers[&args].contents[..], [7; LEN]);
    assert!(shares_with_world(&scene.world, &snapshot, args));
}
