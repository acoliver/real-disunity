use super::*;
use crate::graphics::snapshot::renderers::{renderer_view_reads, reset_renderer_view_reads};

#[test]
fn an_unrelated_plain_transform_does_not_reread_canvas_views() {
    let mut table = canvas_table();
    let unrelated = object(&mut table.pair.scene.world);
    let held = table.pair.scene.frame();
    move_to(&mut table.pair.scene.world, unrelated, Vec3::Y);

    reset_renderer_view_reads();
    let moved = table.pair.scene.frame();
    assert_eq!(moved.renderers.len(), 4);
    assert_eq!(renderer_view_reads(), 0);
    assert!(moved.renderers.ptr_eq(&held.renderers));
}

#[test]
fn an_unrelated_mesh_move_rereads_only_that_view_on_a_warm_canvas() {
    let mut table = canvas_table();
    let first = table.pair.scene.frame();
    move_to(&mut table.pair.scene.world, table.pair.a, Vec3::X * 2.0);

    reset_renderer_view_reads();
    let moved = table.pair.scene.frame();
    assert_eq!(x_of(&moved.renderers[0]), (2.0_f32).to_bits());
    assert_eq!(moved.renderers[1..], first.renderers[1..]);
    assert_eq!(renderer_view_reads(), 1);
}

#[test]
fn moving_a_canvas_root_rereads_its_canvas_dependent_views() {
    let mut table = canvas_table();
    let first = table.pair.scene.frame();
    move_to(&mut table.pair.scene.world, table.root, Vec3::Z * 3.0);

    reset_renderer_view_reads();
    let moved = table.pair.scene.frame();
    assert_eq!(moved.renderers[..2], first.renderers[..2]);
    assert_ne!(moved.renderers[2..], first.renderers[2..]);
    assert_eq!(renderer_view_reads(), 2);
}

#[test]
fn returning_canvas_leaf_merges_without_changing_surviving_views_or_order() {
    let mut table = canvas_table();
    let first = table.pair.scene.frame();
    let [(hidden, first_leaf), (_, second_leaf)] = table.leaves;

    table.pair.scene.world.set_active(hidden, false).unwrap();
    let hidden_frame = table.pair.scene.frame();
    assert_eq!(hidden_frame.renderers.len(), 3);
    assert_eq!(renderer_work(&table.pair.scene), ["renderer merge"]);
    assert!(
        hidden_frame
            .renderers
            .iter()
            .any(|view| view.component == second_leaf)
    );
    let surviving_revisions = |frame: &GraphicsSnapshot| {
        frame
            .renderers
            .iter()
            .zip(frame.renderer_revisions.iter())
            .map(|(view, revision)| (view.component, *revision))
            .collect::<Vec<_>>()
    };
    let still_visible = first
        .renderers
        .iter()
        .zip(first.renderer_revisions.iter())
        .filter(|(view, _)| view.component != first_leaf)
        .map(|(view, revision)| (view.component, *revision))
        .collect::<Vec<_>>();
    assert_eq!(surviving_revisions(&hidden_frame), still_visible);

    table.pair.scene.world.set_active(hidden, true).unwrap();
    reset_renderer_view_reads();
    let returned = table.pair.scene.frame();
    assert_eq!(returned.renderers.len(), 4);
    assert_eq!(renderer_work(&table.pair.scene), ["renderer merge"]);
    // Reactivation is a membership edit. Both leaves must be read again.
    assert_eq!(renderer_view_reads(), 2);
    assert_eq!(returned.renderers.as_slice(), first.renderers.as_slice());
}

#[test]
fn prior_canvas_snapshot_keeps_its_views_after_a_mesh_move() {
    let mut table = canvas_table();
    let held = table.pair.scene.frame();
    let held_mesh = held.renderers[0].clone();
    move_to(&mut table.pair.scene.world, table.pair.a, Vec3::X * 4.0);
    let moved = table.pair.scene.frame();

    assert_eq!(held.renderers[0], held_mesh);
    assert_ne!(moved.renderers[0], held_mesh);
    assert_eq!(x_of(&moved.renderers[0]), (4.0_f32).to_bits());
    assert_eq!(held.renderers[1..], moved.renderers[1..]);
    assert_eq!(held.renderers[0].component, moved.renderers[0].component);
}

#[test]
fn mixed_known_and_unattributed_canvas_change_keeps_a_conservative_full_read() {
    let mut table = canvas_table();
    table.pair.scene.frame();
    move_to(&mut table.pair.scene.world, table.pair.a, Vec3::X);
    table
        .pair
        .scene
        .world
        .notify_sibling_order(table.pair.b)
        .unwrap();

    reset_renderer_view_reads();
    let refreshed = table.pair.scene.frame();
    assert_eq!(refreshed.renderers.len(), 4);
    assert_eq!(renderer_view_reads(), 4);
}

#[test]
fn changing_the_cull_mask_reuses_canvas_views_after_an_independent_move() {
    let mut table = canvas_table();
    let scene = &mut table.pair.scene;
    scene.world.set_layer(table.pair.b, 1).unwrap();
    let held = scene.frame();
    assert_eq!(held.renderers.len(), 4);

    // Change the capture without editing the camera or any renderer membership.
    move_to(&mut scene.world, table.pair.a, Vec3::X);
    scene
        .world
        .record_offscreen(OffscreenWork::Cull {
            id: 1,
            camera: scene.camera,
            culling_mask: 1,
            planes: Vec::new(),
            options: 0,
        })
        .unwrap();
    reset_renderer_view_reads();
    let merged = take(&mut scene.world);
    assert_eq!(renderer_work(scene), ["renderer merge"]);
    assert_eq!(merged.renderers.len(), 3);
    assert_eq!(merged.renderers[0].component, table.pair.a_renderer);
    assert_eq!(x_of(&merged.renderers[0]), 1.0_f32.to_bits());
    assert_eq!(merged.renderers[1..], held.renderers[2..]);
    assert_eq!(merged.renderer_sets.as_slice(), [vec![0, 1, 2]]);
    assert_eq!(renderer_view_reads(), 1);
}

#[test]
fn a_transform_touching_one_leaf_keeps_whole_canvas_invalidation() {
    let mut table = canvas_table();
    let scene = &mut table.pair.scene;
    let held = scene.frame();
    move_to(&mut scene.world, table.leaves[0].0, Vec3::Z);
    reset_renderer_view_reads();
    let changed = scene.frame();
    assert_ne!(changed.renderers[2..], held.renderers[2..]);
    assert_eq!(renderer_view_reads(), 2);
}
