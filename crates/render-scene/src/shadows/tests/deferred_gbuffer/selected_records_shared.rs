use super::selected_records::{
    SelectedSource as Source, prepass_pixels, prepass_renderer, prepass_scene,
    selected_frame as selected, selected_renderer,
};
use super::*;
use crate::object::{GameMaterialInputUpdate, GroupData, InstanceGroup};
use parking_lot::Mutex;
use std::sync::Arc;

pub(super) fn group(id: u64, color: [f32; 4], x: f32) -> InstanceGroup {
    super::group_behavior::group(
        id,
        color,
        x,
        [glam::Vec3::splat(-0.3), glam::Vec3::splat(0.3)],
    )
}

fn registered_programs() -> GameMaterialPrograms {
    let mut programs = GameMaterialPrograms::default();
    programs.register(super::groups::group_program());
    programs
        .register_group(group(150, [0.8, 0.4, 0.2, 1.0], 0.0))
        .unwrap();
    programs
        .register_group(group(141, [1.0, 0.0, 0.0, 1.0], -0.4))
        .unwrap();
    programs
}

pub(super) fn renderer(context: &GpuContext, source: Arc<Source>) -> ShadowedScene {
    selected_renderer(context, source, &registered_programs())
}

pub(super) fn render_pixels(renderer: &mut ShadowedScene, context: &GpuContext) -> Vec<[u8; 4]> {
    frame(renderer, context);
    read_rgba8(context, &renderer.scene_mut().gbuffer_texture(0).unwrap())
}

fn group_record_bytes(context: &GpuContext) -> u64 {
    context
        .submission()
        .census()
        .snapshot()
        .owners()
        .iter()
        .find(|(owner, _)| owner == "declared instance group records")
        .map_or(0, |(_, bytes)| *bytes)
}

const RECORD_GROUPS: [u64; 3] = [131, 132, 133];

fn identities(renderer: &mut ShadowedScene) -> [usize; 3] {
    RECORD_GROUPS.map(|id| {
        renderer
            .scene_mut()
            .declared_group_identity_for_test(id)
            .unwrap()
    })
}

fn record_buffers(renderer: &mut ShadowedScene) -> [wgpu::Buffer; 3] {
    RECORD_GROUPS.map(|id| {
        renderer
            .scene_mut()
            .declared_group_buffer_for_test(id)
            .unwrap()
    })
}

fn assert_only_group_132_was_replaced(
    renderer: &mut ShadowedScene,
    first_identities: &[usize; 3],
    first_buffers: &[wgpu::Buffer; 3],
) {
    let after_identities = identities(renderer);
    let after_buffers = record_buffers(renderer);
    for (at, id) in RECORD_GROUPS.into_iter().enumerate() {
        let kept = id != 132;
        assert_eq!(
            first_identities[at] == after_identities[at],
            kept,
            "prepared group {id}"
        );
        assert_eq!(
            first_buffers[at] == after_buffers[at],
            kept,
            "record buffer of group {id}"
        );
    }
}

fn update_registered(renderer: &mut ShadowedScene, updated: InstanceGroup) {
    let GroupData::Records(bytes) = updated.data else {
        panic!("records group uses record data");
    };
    renderer
        .scene_mut()
        .update_game_material_inputs(
            0,
            &[GameMaterialInputUpdate::GroupRecords {
                group: updated.id,
                bytes,
            }],
        )
        .unwrap();
}

fn assert_empty_update_keeps_the_list(renderer: &mut ShadowedScene) {
    let list = renderer.scene_mut().declared_group_list_identity_for_test();
    renderer
        .scene_mut()
        .update_game_material_inputs(0, &[])
        .unwrap();
    assert_eq!(
        list,
        renderer.scene_mut().declared_group_list_identity_for_test(),
        "an empty group update does not rebuild the active list"
    );
}

#[test]
fn selected_records_reuse_unchanged_buffers_and_replace_only_changed_records() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = context();
    let source = Arc::new(Source(Mutex::new(selected(vec![
        group(131, [1.0, 0.0, 0.0, 1.0], -0.5),
        group(132, [0.0, 1.0, 0.0, 1.0], 0.0),
        group(133, [0.0, 0.0, 1.0, 1.0], 0.5),
    ]))));
    let mut renderer = renderer(&context, source.clone());
    let uploaded = || context.submission().upload_staging().uploaded_bytes;
    render_pixels(&mut renderer, &context);
    let active_before = renderer.scene_mut().selected_declared_frame().unwrap();
    let first_groups = active_before.groups.clone();
    let first_identities = identities(&mut renderer);
    let first_buffers = record_buffers(&mut renderer);
    let baseline_bytes = group_record_bytes(&context);
    let before_unchanged = uploaded();
    render_pixels(&mut renderer, &context);
    let unchanged_upload = uploaded() - before_unchanged;
    let unchanged = renderer.scene_mut().selected_declared_frame().unwrap();
    assert!(
        Arc::ptr_eq(&active_before, &unchanged),
        "unchanged selection keeps the active list"
    );
    assert_eq!(group_record_bytes(&context), baseline_bytes);
    assert_eq!(
        record_buffers(&mut renderer),
        first_buffers,
        "an unchanged frame keeps every record buffer"
    );
    *source.0.lock() = selected(vec![
        group(131, [1.0, 0.0, 0.0, 1.0], -0.5),
        group(132, [1.0, 1.0, 0.0, 1.0], 0.0),
        group(133, [0.0, 0.0, 1.0, 1.0], 0.5),
    ]);
    let changed = render_pixels(&mut renderer, &context);
    assert!(changed.contains(&[255, 255, 0, 255]));
    let after_groups = renderer.scene_mut().selected_declared_frame().unwrap();
    assert_eq!(first_groups.len(), after_groups.groups.len());
    assert_only_group_132_was_replaced(&mut renderer, &first_identities, &first_buffers);

    // Setup and the transition to an empty selection are outside the measured frame.
    *source.0.lock() = selected(Vec::new());
    render_pixels(&mut renderer, &context);
    let before_empty = uploaded();
    render_pixels(&mut renderer, &context);
    let empty_upload = uploaded() - before_empty;
    let empty = renderer.scene_mut().selected_declared_frame().unwrap();
    assert!(empty.groups.is_empty());
    assert_eq!(
        unchanged_upload, empty_upload,
        "unchanged frame adds no group-record upload beyond frame overhead"
    );
}

#[test]
fn a_group_records_update_is_visible_when_the_source_returns_before_upload() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = context();
    let source = Arc::new(Source(Mutex::new(selected(Vec::new()))));
    let mut renderer = renderer(&context, source.clone());
    renderer.scene_mut().set_deferred_route(Some(route()));
    render_pixels(&mut renderer, &context);
    let updated = group(141, [0.0, 0.0, 1.0, 1.0], -0.4);
    let GroupData::Records(bytes) = &updated.data else {
        panic!("records group uses record data");
    };
    let bytes = bytes.clone();
    renderer
        .scene_mut()
        .update_game_material_inputs(
            0,
            &[GameMaterialInputUpdate::GroupRecords { group: 141, bytes }],
        )
        .unwrap();
    *source.0.lock() = selected(vec![updated]);
    renderer
        .scene_mut()
        .set_deferred_route(Some(route().with_group_source(source)));
    assert!(render_pixels(&mut renderer, &context).contains(&[0, 0, 255, 255]));
}

#[derive(Debug, PartialEq, Eq)]
struct RegisteredRecords {
    bytes: u64,
    buffers: [wgpu::Buffer; 2],
    identities: [usize; 2],
}

fn registered_records(renderer: &mut ShadowedScene, context: &GpuContext) -> RegisteredRecords {
    let scene = renderer.scene_mut();
    let ids = [141, 150];
    RegisteredRecords {
        bytes: group_record_bytes(context),
        buffers: ids.map(|id| scene.declared_group_buffer_for_test(id).unwrap()),
        identities: ids.map(|id| scene.declared_group_identity_for_test(id).unwrap()),
    }
}

/// Leaves the source through a route without one and checks what the registered groups draw.
fn assert_restored_registered_groups(
    renderer: &mut ShadowedScene,
    context: &GpuContext,
    registered: &RegisteredRecords,
) {
    // Only the sourced group is visible to the active-list hooks until restoration.
    let source = renderer
        .scene_mut()
        .declared_group_buffer_for_test(151)
        .unwrap();
    let extra = source.size();
    assert_eq!(extra, 32, "one colour and one offset record");
    drop(source);
    assert_eq!(group_record_bytes(context), registered.bytes + extra);
    renderer.scene_mut().set_deferred_route(None);
    renderer.scene_mut().set_deferred_route(Some(route()));
    assert_eq!(
        group_record_bytes(context),
        registered.bytes,
        "restoration releases the sourced record allocation"
    );
    let restored = render_pixels(renderer, context);
    assert_eq!(&registered_records(renderer, context), registered);
    assert!(restored.contains(&[255, 0, 0, 255]), "registered group 141");
    assert!(
        !restored.contains(&[255, 0, 255, 255]),
        "last source colour"
    );
    assert!(
        restored.contains(&[0, 0, 255, 255]),
        "registered update survives: {restored:?}"
    );
    assert!(
        !restored.contains(&[255, 255, 0, 255]),
        "source list is no longer active"
    );
}

#[test]
fn route_restore_keeps_registered_record_updates_across_source_and_no_route() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = context();
    let source = Arc::new(Source(Mutex::new(selected(vec![group(
        151,
        [1.0, 0.0, 0.0, 1.0],
        0.0,
    )]))));
    let mut renderer = renderer(&context, source.clone());
    assert!(render_pixels(&mut renderer, &context).contains(&[255, 0, 0, 255]));
    let installed = renderer.scene_mut().installed_programs_for_test();
    let declared_counts = renderer.scene_mut().declared_program_counts(0);
    let registered = renderer.scene_mut().selected_declared_frame().unwrap();
    assert_empty_update_keeps_the_list(&mut renderer);
    let after_empty_update = renderer.scene_mut().selected_declared_frame().unwrap();
    assert!(
        Arc::ptr_eq(&registered, &after_empty_update),
        "an empty group update keeps the selected frame"
    );
    renderer.scene_mut().set_deferred_route(Some(route()));
    let before = render_pixels(&mut renderer, &context);
    assert!(before.contains(&[204, 102, 51, 255]));
    update_registered(&mut renderer, group(150, [0.0, 0.0, 1.0, 1.0], 0.0));
    // Do not draw the pending blue update before switching back to the source.
    let baseline = registered_records(&mut renderer, &context);
    assert_eq!(baseline.bytes, 2 * 32);
    *source.0.lock() = selected(vec![group(151, [0.0, 1.0, 0.0, 1.0], 0.0)]);
    renderer
        .scene_mut()
        .set_deferred_route(Some(route().with_group_source(source.clone())));
    assert!(render_pixels(&mut renderer, &context).contains(&[0, 255, 0, 255]));
    assert_empty_update_keeps_the_list(&mut renderer);
    *source.0.lock() = selected(vec![group(151, [1.0, 1.0, 0.0, 1.0], 0.0)]);
    assert!(render_pixels(&mut renderer, &context).contains(&[255, 255, 0, 255]));
    let next_source = Arc::new(Source(Mutex::new(selected(vec![group(
        151,
        [1.0, 0.0, 1.0, 1.0],
        0.0,
    )]))));
    renderer
        .scene_mut()
        .set_deferred_route(Some(route().with_group_source(next_source)));
    assert!(render_pixels(&mut renderer, &context).contains(&[255, 0, 255, 255]));
    assert_restored_registered_groups(&mut renderer, &context, &baseline);
    assert_eq!(
        installed,
        renderer.scene_mut().installed_programs_for_test()
    );
    assert_eq!(
        declared_counts,
        renderer.scene_mut().declared_program_counts(0)
    );
}

#[test]
fn changing_route_without_a_source_keeps_registered_groups_drawable() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = context();
    // Registered group 141 is red. Give 151 its own colour and a separate span of the image.
    let marker = [204, 0, 204, 255];
    let source = Arc::new(Source(Mutex::new(selected(vec![group(
        151,
        [0.8, 0.0, 0.8, 1.0],
        0.65,
    )]))));
    let mut renderer = renderer(&context, source);
    let sourced = render_pixels(&mut renderer, &context);
    assert!(sourced.contains(&marker));
    assert!(!sourced.contains(&[255, 0, 0, 255]));
    assert!(!sourced.contains(&[204, 102, 51, 255]));
    renderer.scene_mut().set_deferred_route(Some(route()));
    let pixels = render_pixels(&mut renderer, &context);
    assert!(pixels.contains(&[204, 102, 51, 255]));
    assert!(pixels.contains(&[255, 0, 0, 255]));
    assert!(!pixels.contains(&marker));
    let records = group(150, [0.0, 0.0, 1.0, 1.0], 0.0);
    let GroupData::Records(bytes) = records.data else {
        panic!("records group uses record data");
    };
    renderer
        .scene_mut()
        .update_game_material_inputs(
            0,
            &[GameMaterialInputUpdate::GroupRecords { group: 150, bytes }],
        )
        .unwrap();
    let final_pixels = render_pixels(&mut renderer, &context);
    assert!(final_pixels.contains(&[0, 0, 255, 255]));
    assert!(
        final_pixels.contains(&[255, 0, 0, 255]),
        "registered group 141 remains drawable"
    );
    assert!(!final_pixels.contains(&[204, 102, 51, 255]));
    assert!(
        !final_pixels.contains(&marker),
        "sourced group 151 is not active"
    );
}

#[test]
fn changing_route_to_independent_depth_draws_the_selected_records() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = context();
    let source = Arc::new(Source(Mutex::new(selected(vec![group(
        161,
        [0.2, 0.6, 0.8, 1.0],
        0.0,
    )]))));
    let scene = prepass_scene();
    let mut renderer = prepass_renderer(&context, &scene, &registered_programs());
    renderer.scene_mut().set_deferred_route(Some(
        route().with_frame_depth().with_group_source(source.clone()),
    ));
    let shared = prepass_pixels(&context, &scene, &mut renderer);
    assert!(shared.contains(&[51, 153, 204, 255]));
    renderer
        .scene_mut()
        .set_deferred_route(Some(route().with_group_source(source)));
    let independent = prepass_pixels(&context, &scene, &mut renderer);
    assert!(independent.contains(&[51, 153, 204, 255]));
    assert_eq!(
        shared, independent,
        "changing depth route preserves selected records"
    );
}

#[test]
fn installing_programs_while_sourced_drops_the_kept_registered_groups() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = context();
    let source = Arc::new(Source(Mutex::new(selected(vec![group(
        151,
        [1.0, 0.0, 0.0, 1.0],
        0.0,
    )]))));
    let mut renderer = renderer(&context, source);
    assert!(render_pixels(&mut renderer, &context).contains(&[255, 0, 0, 255]));
    let mut programs = GameMaterialPrograms::default();
    programs.register(super::groups::group_program());
    programs
        .register_group(group(170, [0.0, 1.0, 0.0, 1.0], 0.0))
        .unwrap();
    renderer
        .scene_mut()
        .set_game_material_programs(&programs)
        .unwrap();
    renderer.scene_mut().set_deferred_route(Some(route()));
    let pixels = render_pixels(&mut renderer, &context);
    assert!(pixels.contains(&[0, 255, 0, 255]));
    assert!(!pixels.contains(&[255, 0, 0, 255]));
    assert!(
        !pixels.contains(&[204, 102, 51, 255]),
        "old registered group 150 is not active after installing programs"
    );
}
