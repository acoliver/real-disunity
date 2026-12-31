//! Ordinary and synchronous builds each keep the lists of their own last publication. A
//! synchronous segment between two ordinary builds leaves the ordinary lists to replay, and
//! whatever it changed in the world still invalidates the lists that read it.

use std::cell::Cell;
use std::sync::Arc;

use worldrunner_render_program::layers::PropertyLayer;
use worldrunner_render_program::unity::offscreen::frame::{OffscreenFrame, Record};
use worldrunner_render_program::unity::offscreen::{BuildKind, BuildOffer, ReplayMetrics};

use super::super::texture;
use super::{
    Rig, TARGET, VIEW_TINT, alpha, crowded, item, list, lists_frame, masked, noop, records,
    set_separate_mesh_with_new_layout, warmed,
};

/// What one offered build did, and why the lists it built were not replayed.
#[derive(Debug)]
struct Offered {
    built: u64,
    replayed: u64,
    replay: ReplayMetrics,
}

/// Builds `frame` as work of `kind`, or `None` when the build is refused.
fn offered(rig: &mut Rig, frame: &OffscreenFrame, kind: BuildKind) -> Option<Offered> {
    let replay = Cell::default();
    let before = rig.runtime.stats();
    rig.state
        .build_offer(
            &mut rig.runtime,
            &rig.arena,
            frame,
            BuildOffer {
                kind,
                record_offset: 0,
                record_slots: None,
                retain_selections: false,
                replay: Some(&replay),
            },
            None,
        )
        .ok()?;
    let after = rig.runtime.stats();
    Some(Offered {
        built: after.lists_built - before.lists_built,
        replayed: after.lists_replayed - before.lists_replayed,
        replay: replay.get(),
    })
}

fn ordinary(rig: &mut Rig, frame: &OffscreenFrame) -> Offered {
    offered(rig, frame, BuildKind::Ordinary).expect("the ordinary frame builds")
}

fn synchronous(rig: &mut Rig, frame: &OffscreenFrame) -> Offered {
    offered(rig, frame, BuildKind::Sync).expect("the synchronous segment builds")
}

/// A segment with another record layout than the frame's: one list that draws renderer 1, after
/// two globals, and nothing else.
fn segment(frame: &OffscreenFrame) -> OffscreenFrame {
    let shared = Arc::new(PropertyLayer::default());
    OffscreenFrame {
        records: vec![
            Record::Globals(masked(15.0)),
            Record::Globals(Arc::clone(&frame.globals)),
            list(TARGET, &shared, vec![item(1, alpha())]),
        ],
        ..frame.clone()
    }
}

/// Warms the ordinary frame, runs the segment once, and returns both frames. The ordinary frame
/// holds three lists and the segment one.
fn warmed_pair(rig: &mut Rig) -> (OffscreenFrame, OffscreenFrame) {
    let mut frame = lists_frame(rig);
    warmed(rig, &frame);
    let between = segment(&frame);
    let first = synchronous(rig, &between);
    assert_eq!((first.built, first.replayed), (1, 0), "{first:?}");
    frame.records = records(&frame, 15.0, VIEW_TINT);
    (frame, between)
}

#[test]
fn a_synchronous_segment_between_two_ordinary_builds_leaves_the_ordinary_lists_to_replay() {
    let mut control = noop();
    let mut frame = lists_frame(&mut control);
    warmed(&mut control, &frame);
    frame.records = records(&frame, 15.0, VIEW_TINT);
    let expected = ordinary(&mut control, &frame);
    assert_eq!((expected.built, expected.replayed), (0, 3), "{expected:?}");

    let mut rig = noop();
    let (frame, between) = warmed_pair(&mut rig);
    let after = ordinary(&mut rig, &frame);
    assert_eq!(after.replayed, expected.replayed, "{after:?}");
    assert_eq!(after.built, 0, "{after:?}");
    assert_eq!(
        after.replay,
        ReplayMetrics {
            eligible: 3,
            global_diffs: 2,
            ..Default::default()
        }
    );
    // The segment's own lists are still there for the next segment.
    let again = synchronous(&mut rig, &between);
    assert_eq!((again.built, again.replayed), (0, 1), "{again:?}");
}

#[test]
fn repeated_alternation_replays_both_kinds_every_round() {
    let mut rig = noop();
    let (mut frame, between) = warmed_pair(&mut rig);
    for round in 0..10 {
        frame.records = records(&frame, 15.0, VIEW_TINT);
        let main = ordinary(&mut rig, &frame);
        assert_eq!((main.built, main.replayed), (0, 3), "{round}: {main:?}");
        let side = synchronous(&mut rig, &between);
        assert_eq!((side.built, side.replayed), (0, 1), "{round}: {side:?}");
        assert_eq!(side.replay.missing_ordinary, 0, "{round}: {side:?}");
        assert_eq!(main.replay.missing_sync, 0, "{round}: {main:?}");
    }
}

/// The frame and segment with `ALBEDO`, which the second renderer's material samples, a render
/// texture that no build has written, and a segment that draws into it.
fn sampling_a_render_texture(rig: &mut Rig) -> (OffscreenFrame, OffscreenFrame) {
    let (mut frame, mut between) = warmed_pair(rig);
    for target in [&mut frame, &mut between] {
        target
            .render_textures
            .push(texture(super::super::ALBEDO.0, [8, 8]));
    }
    let shared = Arc::new(PropertyLayer::default());
    between.records = vec![list(super::super::ALBEDO, &shared, vec![item(1, alpha())])];
    (frame, between)
}

#[test]
fn a_segment_that_writes_a_texture_the_frame_samples_rebuilds_only_the_lists_that_sample_it() {
    let mut rig = noop();
    let (frame, between) = sampling_a_render_texture(&mut rig);
    // Declaring the texture is a change of the world, so settle the frame under it first.
    ordinary(&mut rig, &frame);
    let settled = ordinary(&mut rig, &frame);
    assert_eq!((settled.built, settled.replayed), (0, 3), "{settled:?}");
    let written = synchronous(&mut rig, &between);
    assert_eq!(written.built, 1, "{written:?}");

    let after = ordinary(&mut rig, &frame);
    assert_eq!((after.built, after.replayed), (1, 2), "{after:?}");
    assert_eq!(after.replay.missing_sync, 0, "{after:?}");
    // The segment's write changed the texture's revision, which the list's stamp holds as a
    // dependency of the world outside the list.
    assert_eq!(after.replay.stamp_world, 1, "{after:?}");
    let next = ordinary(&mut rig, &frame);
    assert_eq!((next.built, next.replayed), (0, 3), "{next:?}");
}

#[test]
fn a_mesh_layout_change_between_two_builds_rebuilds_only_its_list() {
    let mut rig = noop();
    let (frame, between) = warmed_pair(&mut rig);
    synchronous(&mut rig, &between);
    set_separate_mesh_with_new_layout(&mut rig, 0.25);
    let after = ordinary(&mut rig, &frame);
    assert_eq!((after.built, after.replayed), (1, 2), "{after:?}");
    assert_eq!(after.replay.missing_sync, 0, "{after:?}");
}

#[test]
fn a_segment_that_replaces_the_constants_buffer_makes_the_ordinary_lists_stale() {
    let mut rig = noop();
    let (mut frame, mut between) = warmed_pair(&mut rig);
    between.records = crowded(&between, 80);
    let grown = synchronous(&mut rig, &between);
    assert_eq!(grown.built, 3, "{grown:?}");

    frame.records = records(&frame, 15.0, VIEW_TINT);
    let after = ordinary(&mut rig, &frame);
    // The lists replayed against the old buffer, found it replaced, and were planned again.
    assert_eq!((after.built, after.replayed), (3, 0), "{after:?}");
    assert_eq!(after.replay.disabled, 3, "{after:?}");
    assert_eq!(after.replay.missing_sync, 0, "{after:?}");
    frame.records = records(&frame, 15.0, VIEW_TINT);
    let next = ordinary(&mut rig, &frame);
    assert_eq!((next.built, next.replayed), (0, 3), "{next:?}");
}

#[test]
fn a_refused_segment_publishes_nothing_and_the_ordinary_lists_still_replay() {
    let mut rig = noop();
    let (mut frame, mut between) = warmed_pair(&mut rig);
    // Control: the segment replays when nothing refused it before.
    let control = synchronous(&mut rig, &between);
    assert_eq!((control.built, control.replayed), (0, 1), "{control:?}");

    between.records.push(Record::GenerateMips {
        texture: worldrunner_render_program::ids::TextureId(999),
    });
    assert!(offered(&mut rig, &between, BuildKind::Sync).is_none());
    frame.records = records(&frame, 15.0, VIEW_TINT);
    let after = ordinary(&mut rig, &frame);
    assert_eq!((after.built, after.replayed), (0, 3), "{after:?}");
    between.records.pop();
    // Any refused build, ordinary ones included, makes the next build of the same kind miss on
    // effects once, whatever the books hold. The segment's book still holds its list: the miss is
    // on effects, not on a missing entry, and the build after replays.
    let side = synchronous(&mut rig, &between);
    assert_eq!((side.built, side.replayed), (1, 0), "{side:?}");
    assert_eq!(
        side.replay,
        ReplayMetrics {
            eligible: 1,
            effects: 1,
            global_diffs: 1,
            // The refused build left other allocations behind, so the first check, the imports,
            // already differs.
            effects_imports: 1,
            ..Default::default()
        }
    );
    let settled = synchronous(&mut rig, &between);
    assert_eq!((settled.built, settled.replayed), (0, 1), "{settled:?}");
}
