//! A synchronous segment whose build the budget refuses gives back what its snapshot does not
//! name and builds again, so a drained camera list keeps the texture snapshot copy it needs.

use worldrunner_render_program::ids::TextureId;
use worldrunner_world_simulation::graphics::{OffscreenWork, TargetRef, TextureRef};

use super::segment_recovery::{adapt, camera_record};
use super::*;
use crate::offscreen::tests::flush::{
    camera_and_renderer, half_quad, host_with_budget, record_render,
};
use crate::offscreen::tests::gpu::{Quad, SIDE, shader, vector};
use crate::offscreen::tests::support::{material, render_texture, snapshot, world};

const BIG: u32 = 128;
const BIG_BYTES: u64 = BIG as u64 * BIG as u64 * 4;
const HUGE: u64 = 64 << 20;

/// What building a segment of one camera render and a texture snapshot copy of its target came to.
struct Segment {
    built: Result<(OffscreenOperations, usize), FlushError>,
    report: Report,
    expected_kept: usize,
    live: u64,
    unchanged_reused: u64,
    unchanged_selected: u64,
}

/// Flushes an unreferenced large texture into the host so the next frame does not name it.
fn hold_unnamed_texture(host: &mut OffscreenHost, world: &mut World) {
    let blit = shader(world, "blit");
    let blit = material(world, blit);
    let source = render_texture(world, [SIDE, SIDE]);
    let big = render_texture(world, [BIG, BIG]);
    world
        .record_offscreen(OffscreenWork::Blit {
            source: TextureRef::Render(source),
            target: TargetRef::Render(big),
            material: Some(blit),
            pass: 0,
        })
        .unwrap();
    host.flush(&snapshot(world), &Quad).unwrap();
    host.settle();
}

fn changed_material_builds_fresh_constants(
    host: &mut OffscreenHost,
    world: &mut World,
    material: worldrunner_world_simulation::graphics::MaterialId,
    camera: worldrunner_render_program::ids::CameraId,
    height: worldrunner_world_simulation::graphics::RenderTextureId,
) {
    vector(world, material, "_Tint", [0.75, 0.0, 0.0, 1.0]);
    record_render(world, camera, height);
    let mut changed = adapt(host, &snapshot(world));
    let (_, changed_source) = camera_record(&changed.frame);
    let changed_copy = matching_copy(&mut changed.frame, changed_source, ids::ui_snapshot(10));
    changed.frame.records.push(changed_copy);
    let changed_records = changed.frame.records.clone();
    let before_changed = host.test_runtime_stats();
    let mut changed_report = Report::default();
    let changed_build =
        host.build_segment(&mut changed.frame, changed_records, 11, &mut changed_report);
    assert!(changed_build.is_ok(), "{:?}", changed_report.failures);
    let after_changed = host.test_runtime_stats();
    assert!(
        after_changed.blocks_packed > before_changed.blocks_packed,
        "changed material must build fresh constants for the retained later slot: {before_changed:?} -> {after_changed:?}"
    );
    assert!(after_changed.plans_reused > before_changed.plans_reused);
}

/// Flushes a blit into a `BIG` render texture when `hold_unnamed`, so that the host holds storage
/// the next frame does not name, then builds the camera segment and its copy on a host that may
/// hold `budget` bytes.
fn segment(budget: u64, hold_unnamed: bool) -> Segment {
    let directory = tempfile::tempdir().unwrap();
    let mut host = host_with_budget(directory.path(), budget);
    let mut world = world();
    if hold_unnamed {
        hold_unnamed_texture(&mut host, &mut world);
    }
    let height = render_texture(&mut world, [BIG, BIG]);
    let (camera, material) = camera_and_renderer(&mut world, "camera");
    half_quad(&mut world, material, 0.5);
    record_render(&mut world, camera, height);
    let mut adapted = adapt(&mut host, &snapshot(&mut world));
    let (_, source) = camera_record(&adapted.frame);
    let copy = matching_copy(&mut adapted.frame, source, ids::ui_snapshot(9));
    let mut records = adapted.frame.records.clone();
    records.push(copy);
    let expected_kept = records.iter().filter(|record| !is_state(record)).count();
    let mut report = Report::default();
    let built = host.build_segment(&mut adapted.frame, records.clone(), 11, &mut report);
    let live = host.runtime.live_bytes();
    if built.is_err() {
        return Segment {
            built,
            report,
            expected_kept,
            live,
            unchanged_reused: 0,
            unchanged_selected: 0,
        };
    }
    let before_unchanged = host.test_runtime_stats();
    let mut unchanged_report = Report::default();
    let unchanged = host.build_segment(&mut adapted.frame, records, 11, &mut unchanged_report);
    assert!(unchanged.is_ok(), "{:?}", unchanged_report.failures);
    let after_unchanged = host.test_runtime_stats();
    changed_material_builds_fresh_constants(&mut host, &mut world, material, camera, height);
    Segment {
        built,
        report,
        expected_kept,
        live,
        unchanged_reused: after_unchanged.plans_reused - before_unchanged.plans_reused,
        unchanged_selected: after_unchanged.plans_selected - before_unchanged.plans_selected,
    }
}

/// The largest budget below `live` that the arena's buffers accept, which are whole words.
fn just_under(live: u64) -> u64 {
    (live - 1) & !3
}

fn matching_copy(frame: &mut OffscreenFrame, source: TextureId, target: TextureId) -> Record {
    let mut spec = frame
        .render_textures
        .iter()
        .find(|spec| spec.id == source)
        .unwrap()
        .clone();
    spec.id = target;
    frame.render_textures.push(spec);
    Record::CopyTexture {
        source,
        source_element: 0,
        source_mip: 0,
        target,
        target_element: 0,
        target_mip: 0,
    }
}

#[test]
fn a_refused_build_gives_back_what_the_snapshot_does_not_name_and_keeps_its_snapshot_copy() {
    // Everything fits in a budget with room to spare, and a word short of what the segment
    // takes it does not, unless the render texture no snapshot names is given back first.
    let whole = segment(HUGE, true);
    assert!(whole.built.is_ok());
    let tight = segment(just_under(whole.live), true);

    let (_, kept) = tight.built.expect("the retry builds the whole segment");
    assert_eq!(kept, tight.expected_kept, "the snapshot copy is kept");
    assert_eq!(tight.report.phases.refusals, 0, "{:?}", tight.report.causes);
    assert!(
        tight.report.failures.is_empty(),
        "{:?}",
        tight.report.failures
    );
    assert_eq!(tight.report.reclaimed.targets, 1);
    assert!(tight.report.reclaimed.bytes > 0);
    assert!(
        tight.unchanged_reused > 0,
        "the later slot is reused after reclaim"
    );
    assert_eq!(
        tight.unchanged_selected, 0,
        "unchanged later slot selects nothing"
    );
}

#[test]
fn a_refusal_for_a_lost_snapshot_copy_names_the_error_that_refused_the_build() {
    // Giving back the render texture no snapshot names is not enough: the segment is still a
    // word over the budget, so its snapshot texture is left out and the copy has no target.
    let whole = segment(HUGE, true);
    assert!(whole.built.is_ok());
    let tight = segment(just_under(whole.live - BIG_BYTES), true);

    let error = tight
        .built
        .err()
        .expect("the budget still refuses the segment");
    let FlushError::Offscreen(OffscreenError::Refused(reason)) = &error else {
        panic!("{error}")
    };
    assert!(
        reason.starts_with("a drained camera list's texture snapshot could not be recorded after "),
        "{reason}"
    );
    assert!(reason.contains("over its budget of"), "{reason}");
    assert_eq!(tight.report.reclaimed.targets, 1);
}
