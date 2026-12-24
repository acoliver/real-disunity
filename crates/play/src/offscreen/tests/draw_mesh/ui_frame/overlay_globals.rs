//! Overlay runs sample the globals in effect at the last UI-overlay list draw.
//!
//! The fixture mirrors the game's pipeline: a grab is bound, an overlay list is drawn, and the
//! global is reset to an asset. An overlay run without an owner camera must sample the grab when
//! the last overlay item lies between the grab and the reset, and the reset value otherwise.

use worldrunner_world_simulation::graphics::{OffscreenWork, TargetRef};

use crate::offscreen::{OffscreenHost, UiBatch, UiProgress};

use super::super::stored_assets::Meshes;
use super::globals::{
    BLACK, RESET, allocate_grab, canvas_snapshot, clear, draw_list, filled, flush_canvas_batch,
    new_camera, sample_atlas, sampling_frame, start_with_asset, write_last,
};
use super::{
    BLUE, FlushOutcome, GREEN, GraphicsSnapshot, MESH, Mat4, PlayerKernels, RED, TextureRef,
    UiFrame, World, byte, draw_mesh, flush_atlas, host, identity_view, left_half, read_atlas,
    snapshot, world,
};

fn overlay_item(world: &mut World) {
    world
        .record_offscreen(OffscreenWork::DrawUiOverlay)
        .unwrap();
}

/// Flushes one batch of the frame and refuses any failed record.
fn flush_batch(
    host: &mut OffscreenHost,
    snapshot: &GraphicsSnapshot,
    frame: &UiFrame,
    batch: UiBatch<'_>,
    assets: &Meshes,
) -> FlushOutcome {
    let outcome =
        flush_canvas_batch(host, snapshot, frame, batch, &frame.assets(assets)).expect("flush");
    assert!(
        outcome.report.failures.is_empty(),
        "{:?}",
        outcome.report.examples
    );
    outcome
}

#[test]
fn overlay_run_samples_the_grab_when_the_item_lies_between_grab_and_reset() {
    let mut world = world();
    start_with_asset(&mut world);
    let red = filled(&mut world, [1., 0., 0., 1.]);
    write_last(&mut world, TextureRef::Render(red));
    overlay_item(&mut world);
    write_last(&mut world, RESET);

    let atlas = sample_atlas(&mut world, &[None], BLACK);
    assert_eq!(atlas.at(0, 0), RED, "overlay samples the grab at the item");
    assert!(atlas.is([0, 0, 2, 2], RED));
}

#[test]
fn overlay_run_uses_the_last_item_when_two_items_appear() {
    let mut world = world();
    start_with_asset(&mut world);
    let red = filled(&mut world, [1., 0., 0., 1.]);
    let blue = filled(&mut world, [0., 0., 1., 1.]);
    write_last(&mut world, TextureRef::Render(red));
    overlay_item(&mut world);
    write_last(&mut world, TextureRef::Render(blue));
    overlay_item(&mut world);
    write_last(&mut world, RESET);

    let atlas = sample_atlas(&mut world, &[None], BLACK);
    assert_eq!(atlas.at(0, 0), BLUE, "the last overlay item wins");
    assert!(atlas.is([0, 0, 2, 2], BLUE));
}

#[test]
fn overlay_run_in_a_prefix_samples_the_grab_when_the_reset_is_in_the_final_batch() {
    let mut world = world();
    start_with_asset(&mut world);
    let red = filled(&mut world, [1., 0., 0., 1.]);
    write_last(&mut world, TextureRef::Render(red));
    overlay_item(&mut world);
    let (frame, prefix, assets) = sampling_frame(&mut world, &[None], BLACK);
    let directory = tempfile::tempdir().unwrap();
    let mut host = host(PlayerKernels::new(directory.path()));
    let mut progress = UiProgress::default();
    let prefix_outcome = flush_batch(
        &mut host,
        &prefix,
        &frame,
        UiBatch::Prefix(&mut progress),
        &assets,
    );
    assert!(
        !prefix_outcome.report.built_by_kind.contains_key("DrawMesh"),
        "a prefix must not draw the overlay run"
    );

    write_last(&mut world, RESET);
    let final_snapshot = canvas_snapshot(&mut world, &frame);
    let final_batch = flush_batch(
        &mut host,
        &final_snapshot,
        &frame,
        UiBatch::Final(&progress),
        &assets,
    );
    assert_eq!(final_batch.report.built_by_kind["DrawMesh"], 1);
    let texels = read_atlas(&mut host, &frame, final_snapshot, &frame.assets(&assets));
    assert_eq!(texels[0], RED, "the prefix item keeps the grab");
}

#[test]
fn overlay_run_with_a_prefix_and_a_final_item_uses_the_final_item_and_draws_once() {
    let mut world = world();
    start_with_asset(&mut world);
    let red = filled(&mut world, [1., 0., 0., 1.]);
    write_last(&mut world, TextureRef::Render(red));
    overlay_item(&mut world);
    let (frame, prefix, assets) = sampling_frame(&mut world, &[None], BLACK);
    let directory = tempfile::tempdir().unwrap();
    let mut host = host(PlayerKernels::new(directory.path()));
    let mut progress = UiProgress::default();
    let prefix_outcome = flush_batch(
        &mut host,
        &prefix,
        &frame,
        UiBatch::Prefix(&mut progress),
        &assets,
    );
    assert!(
        !prefix_outcome.report.built_by_kind.contains_key("DrawMesh"),
        "a prefix must not draw the overlay run"
    );

    let blue = filled(&mut world, [0., 0., 1., 1.]);
    write_last(&mut world, TextureRef::Render(blue));
    overlay_item(&mut world);
    write_last(&mut world, RESET);
    let final_snapshot = canvas_snapshot(&mut world, &frame);
    let final_batch = flush_batch(
        &mut host,
        &final_snapshot,
        &frame,
        UiBatch::Final(&progress),
        &assets,
    );
    assert_eq!(
        final_batch.report.built_by_kind["DrawMesh"], 1,
        "the final item replaces the prefix item and the run draws once"
    );
    let texels = read_atlas(&mut host, &frame, final_snapshot, &frame.assets(&assets));
    assert_eq!(
        texels[0], BLUE,
        "the final batch item wins over the prefix item"
    );
}

#[test]
fn overlay_run_without_an_item_samples_the_reset_value() {
    let mut world = world();
    start_with_asset(&mut world);
    let red = filled(&mut world, [1., 0., 0., 1.]);
    write_last(&mut world, TextureRef::Render(red));
    write_last(&mut world, RESET);

    let atlas = sample_atlas(&mut world, &[None], BLACK);
    assert_eq!(
        atlas.at(0, 0),
        BLACK,
        "no overlay item means the frame tail"
    );
    assert!(atlas.is([0, 0, 2, 2], BLACK));
}

#[test]
fn overlay_capture_keeps_its_temporary_texture_after_release_and_reuse() {
    let mut world = world();
    start_with_asset(&mut world);
    let grab = TargetRef::Temporary(42);
    allocate_grab(&mut world, 42);
    clear(&mut world, grab, [1., 0., 0., 1.]);
    write_last(&mut world, TextureRef::Temporary(42));
    overlay_item(&mut world);
    clear(&mut world, grab, [0., 1., 0., 1.]);
    world
        .record_offscreen(OffscreenWork::ReleaseTemporary { name_id: 42 })
        .unwrap();
    allocate_grab(&mut world, 42);
    clear(&mut world, grab, [0., 0., 1., 1.]);
    write_last(&mut world, TextureRef::Temporary(42));
    let prefix = snapshot(&mut world);
    write_last(&mut world, RESET);
    let (frame, final_snapshot, assets) = sampling_frame(&mut world, &[None], BLACK);
    let directory = tempfile::tempdir().unwrap();
    let mut host = host(PlayerKernels::new(directory.path()));
    let mut progress = UiProgress::default();
    let prefix_outcome = flush_batch(
        &mut host,
        &prefix,
        &frame,
        UiBatch::Prefix(&mut progress),
        &assets,
    );
    assert!(!prefix_outcome.report.built_by_kind.contains_key("DrawMesh"));
    assert!(progress.has_draws(), "the overlay item keeps UI work alive");
    assert!(
        progress.textures().next().is_some(),
        "the frozen grab remains retained"
    );
    let final_outcome = flush_batch(
        &mut host,
        &final_snapshot,
        &frame,
        UiBatch::Final(&progress),
        &assets,
    );
    assert_eq!(final_outcome.report.built_by_kind["DrawMesh"], 1);
    let texels = read_atlas(&mut host, &frame, final_snapshot, &frame.assets(&assets));
    assert_eq!(
        texels[0], RED,
        "the list-time allocation survives release and reuse"
    );
}

#[test]
fn camera_and_overlay_captures_keep_their_separate_grabs_across_a_prefix() {
    let mut world = world();
    start_with_asset(&mut world);
    let camera = new_camera(&mut world);
    let red = filled(&mut world, [1., 0., 0., 1.]);
    let green = filled(&mut world, [0., 1., 0., 1.]);
    write_last(&mut world, TextureRef::Render(red));
    draw_list(&mut world, camera, 1);
    write_last(&mut world, TextureRef::Render(green));
    overlay_item(&mut world);
    let prefix = snapshot(&mut world);
    write_last(&mut world, RESET);
    let (frame, final_snapshot, assets) = sampling_frame(&mut world, &[Some(camera), None], BLACK);
    let directory = tempfile::tempdir().unwrap();
    let mut host = host(PlayerKernels::new(directory.path()));
    let mut progress = UiProgress::default();
    let prefix_result = flush_batch(
        &mut host,
        &prefix,
        &frame,
        UiBatch::Prefix(&mut progress),
        &assets,
    );
    assert!(!prefix_result.report.built_by_kind.contains_key("DrawMesh"));
    let final_result = flush_batch(
        &mut host,
        &final_snapshot,
        &frame,
        UiBatch::Final(&progress),
        &assets,
    );
    assert_eq!(final_result.report.built_by_kind["DrawMesh"], 2);
    let texels = read_atlas(&mut host, &frame, final_snapshot, &frame.assets(&assets));
    assert_eq!(
        texels[0], RED,
        "camera canvas retains the first matching grab"
    );
    assert_eq!(
        texels[2], GREEN,
        "overlay run retains the later overlay-list grab"
    );
}

#[test]
fn camera_and_overlay_runs_keep_pixels_at_distinct_places_in_one_whole_batch() {
    let mut world = world();
    start_with_asset(&mut world);
    let camera = new_camera(&mut world);
    let red = filled(&mut world, [1., 0., 0., 1.]);
    let green = filled(&mut world, [0., 1., 0., 1.]);
    write_last(&mut world, TextureRef::Render(red));
    draw_list(&mut world, camera, 1);
    write_last(&mut world, TextureRef::Render(green));
    overlay_item(&mut world);
    write_last(&mut world, RESET);
    let (frame, snapshot, assets) = sampling_frame(&mut world, &[Some(camera), None], BLACK);
    let atlas = flush_atlas(&frame, snapshot, &assets);
    assert_eq!(atlas.at(0, 0), RED);
    assert_eq!(atlas.at(2, 0), GREEN);
}

#[test]
fn later_work_samples_live_globals_after_final_captured_overlay_draw() {
    let mut world = world();
    start_with_asset(&mut world);
    let red = filled(&mut world, [1., 0., 0., 1.]);
    write_last(&mut world, TextureRef::Render(red));
    overlay_item(&mut world);
    let (frame, prefix, mut assets) = sampling_frame(&mut world, &[None], BLUE);
    assets.meshes.insert(MESH, left_half());
    let directory = tempfile::tempdir().unwrap();
    let mut host = host(PlayerKernels::new(directory.path()));
    let mut progress = UiProgress::default();
    flush_batch(
        &mut host,
        &prefix,
        &frame,
        UiBatch::Prefix(&mut progress),
        &assets,
    );

    // The final batch writes no global, so its own draw reads what the captured run left bound.
    let drawn = filled(&mut world, [0.; 4]);
    identity_view(&mut world);
    let sample = super::super::material(&mut world, "ui_global", [1.; 4], [0.; 4]);
    draw_mesh(&mut world, MESH, Mat4::IDENTITY, sample, 0, -1);
    let request = world.request_texture_pixels(drawn, 0, 0, 1, 1).unwrap();
    let final_snapshot = canvas_snapshot(&mut world, &frame);
    let final_batch = flush_batch(
        &mut host,
        &final_snapshot,
        &frame,
        UiBatch::Final(&progress),
        &assets,
    );

    assert_eq!(final_batch.report.built_by_kind["DrawMesh"], 2);
    let answer = final_batch
        .pixels
        .iter()
        .find(|answer| answer.request == request)
        .expect("the later draw's target was read");
    let texel: [u8; 4] = std::array::from_fn(|channel| byte(answer.rgba[channel]));
    assert_eq!(
        texel, BLUE,
        "work after the captured run samples the live global"
    );
}
