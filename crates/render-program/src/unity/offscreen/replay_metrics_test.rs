use rustc_hash::FxHashMap;
use std::cell::Cell;
use std::sync::Arc;

use super::super::frame::{
    CameraUiDraw, DrawList, DrawRaster, GlobalState, Instances, ListDraw, Renderer,
};
use super::super::list_stamp::{Env, Interned, ListMismatch, ListStamp, StampMismatch, Verdict};
use super::super::{BuildKind, BuildMetrics, BuildOffer, ReplayMetrics};
use super::{Attachment, Attachments, Clear, OffscreenFrame, Record, Rig, SCREEN, target};
use crate::ids::{MaterialId, MeshId, RendererId, TextureId};
use crate::layers::PropertyLayer;
use crate::properties::PropertyValue;
use crate::unity::shader::PassSelector;

fn list() -> Record {
    Record::Draws(Arc::new(DrawList {
        camera_ui: None,
        target: Attachments::single(
            Some(Attachment {
                texture: SCREEN,
                mip: 0,
            }),
            None,
        ),
        raster: DrawRaster::default(),
        values: Arc::default(),
        front_face: wgpu::FrontFace::Ccw,
        draws: Vec::new(),
    }))
}

fn frame(records: Vec<Record>) -> OffscreenFrame {
    OffscreenFrame {
        records,
        render_textures: vec![target(SCREEN)],
        ..Default::default()
    }
}

fn measure(rig: &mut Rig, frame: &OffscreenFrame, kind: BuildKind) -> ReplayMetrics {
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
        .expect("the frame builds on noop");
    let after = rig.runtime.stats();
    let counts: ReplayMetrics = replay.get();
    let built = after.lists_built - before.lists_built;
    let hits = after.lists_replayed - before.lists_replayed;
    assert_eq!((counts.eligible + counts.disabled) as u64, built + hits);
    assert_eq!(
        counts.effects,
        counts.effects_imports + counts.effects_tracker + counts.effects_constants
    );
    assert_eq!(
        counts.stamp_list,
        counts.stamp_list_shape + counts.stamp_list_draws + counts.stamp_list_values
    );
    assert_eq!(
        (counts.disabled
            + counts.missing_none
            + counts.missing_ordinary
            + counts.missing_sync
            + counts.effects
            + counts.stamp_list
            + counts.stamp_globals
            + counts.stamp_state_names
            + counts.stamp_record
            + counts.stamp_draws
            + counts.stamp_world) as u64,
        built
    );
    counts
}

#[test]
fn replay_metrics_missing_slots_name_the_kind_of_their_own_book_and_sync_does_not_displace_ordinary()
 {
    use BuildKind::{Ordinary, Sync};
    let mut rig = Rig::new();
    let empty = frame(vec![]);
    let one = frame(vec![list()]);
    let two = frame(vec![list(), list()]);
    assert_eq!(
        measure(&mut rig, &one, Ordinary),
        ReplayMetrics {
            eligible: 1,
            missing_none: 1,
            ..Default::default()
        }
    );
    // No sync build has published, whatever the ordinary builds kept.
    assert_eq!(
        measure(&mut rig, &two, Sync),
        ReplayMetrics {
            eligible: 2,
            missing_none: 2,
            ..Default::default()
        }
    );
    // The sync publication did not replace the ordinary book of one list; only the second misses.
    assert_eq!(
        measure(&mut rig, &two, Ordinary),
        ReplayMetrics {
            eligible: 2,
            missing_ordinary: 1,
            ..Default::default()
        }
    );
    // An unmeasured empty retaining sync build replaces the sync book and leaves the ordinary one.
    rig.state
        .build_offer(
            &mut rig.runtime,
            &rig.arena,
            &empty,
            BuildOffer {
                kind: Sync,
                record_offset: 0,
                record_slots: None,
                retain_selections: false,
                replay: None,
            },
            None,
        )
        .unwrap();
    assert_eq!(
        measure(&mut rig, &one, Ordinary),
        ReplayMetrics {
            eligible: 1,
            ..Default::default()
        }
    );
    assert_eq!(
        measure(&mut rig, &two, Sync),
        ReplayMetrics {
            eligible: 2,
            missing_sync: 2,
            ..Default::default()
        }
    );
}

#[test]
fn replay_metrics_diagnostics_refusals_and_disabled_builds_do_not_publish() {
    use BuildKind::{Ordinary, Sync};
    let mut rig = Rig::new();
    let one = frame(vec![list()]);
    measure(&mut rig, &one, Sync);
    let metrics = BuildMetrics::default();
    rig.state
        .check_measured(&mut rig.runtime, &rig.arena, &one, Some(&metrics))
        .unwrap();
    assert_eq!(metrics.replay.get(), ReplayMetrics::default());
    let replay = Cell::default();
    let bad = frame(vec![
        list(),
        Record::GenerateMips {
            texture: TextureId(999),
        },
    ]);
    let before = rig.runtime.stats();
    assert!(
        rig.state
            .build_offer(
                &mut rig.runtime,
                &rig.arena,
                &bad,
                BuildOffer {
                    kind: Ordinary,
                    record_offset: 0,
                    record_slots: None,
                    retain_selections: false,
                    replay: Some(&replay)
                },
                None
            )
            .is_err()
    );
    let after = rig.runtime.stats();
    assert_eq!(
        (after.lists_built, after.lists_replayed),
        (before.lists_built, before.lists_replayed)
    );
    assert_eq!(replay.get(), ReplayMetrics::default());
    let mut tapped = one.clone();
    tapped.taps.push(0);
    assert_eq!(
        measure(&mut rig, &tapped, Ordinary),
        ReplayMetrics {
            disabled: 1,
            ..Default::default()
        }
    );
    // Only a sync build published, so the ordinary book has nothing for either list.
    assert_eq!(
        measure(&mut rig, &frame(vec![list(), list()]), Ordinary),
        ReplayMetrics {
            eligible: 2,
            missing_none: 2,
            ..Default::default()
        }
    );
    assert_eq!(
        measure(&mut rig, &one, Sync),
        ReplayMetrics {
            eligible: 1,
            ..Default::default()
        }
    );
}

#[test]
fn replay_metrics_effects_failure_is_exclusive_after_stamp_match() {
    let mut rig = Rig::new();
    let clear = Record::Clear {
        target: Attachments::single(
            Some(Attachment {
                texture: SCREEN,
                mip: 0,
            }),
            None,
        ),
        clear: Clear {
            color: Some([0.0, 0.0, 0.0, 1.0]),
            ..Default::default()
        },
    };
    let initial = frame(vec![clear, list()]);
    measure(&mut rig, &initial, BuildKind::Ordinary);
    let no_write = frame(vec![Record::Globals(Arc::default()), list()]);
    assert_eq!(
        measure(&mut rig, &no_write, BuildKind::Ordinary),
        ReplayMetrics {
            eligible: 1,
            effects: 1,
            effects_tracker: 1,
            ..Default::default()
        }
    );
}

const RENDERER: RendererId = RendererId(7);

fn drawn_frame() -> OffscreenFrame {
    let mut inputs = frame(vec![list()]);
    inputs.renderers.insert(
        RENDERER,
        Renderer {
            revision: 0,
            mesh: MeshId(9),
            materials: Arc::default(),
            layer: 0,
            block: Arc::default(),
            slot_blocks: Arc::default(),
            per_draw: Arc::default(),
        },
    );
    let Record::Draws(draws) = &mut inputs.records[0] else {
        unreachable!()
    };
    Arc::make_mut(draws).draws.push(ListDraw {
        renderer: RENDERER,
        slot: 0,
        material: None,
        pass: crate::unity::shader::PassSelector::Index(0).into(),
        instances: Instances::Count(1),
        per_draw: PropertyLayer::default().into(),
    });
    inputs
}

#[test]
fn replay_metrics_moved_list_hits_until_an_empty_frame_replaces_it() {
    use BuildKind::Ordinary;
    let mut rig = Rig::new();
    let mut inputs = frame(vec![list()]);
    measure(&mut rig, &inputs, Ordinary);

    inputs.records.insert(0, Record::Globals(Arc::default()));
    let hit = ReplayMetrics {
        eligible: 1,
        ..Default::default()
    };
    assert_eq!(measure(&mut rig, &inputs, Ordinary), hit);
    assert_eq!(measure(&mut rig, &inputs, Ordinary), hit);
    inputs.records.remove(0);
    assert_eq!(measure(&mut rig, &inputs, Ordinary), hit);

    // Even an empty ordinary publication replaces the previous list.
    measure(&mut rig, &frame(vec![]), Ordinary);
    assert_eq!(
        measure(&mut rig, &inputs, Ordinary),
        ReplayMetrics {
            eligible: 1,
            missing_ordinary: 1,
            ..Default::default()
        }
    );
    assert_eq!(
        measure(&mut rig, &inputs, Ordinary),
        ReplayMetrics {
            eligible: 1,
            ..Default::default()
        }
    );
}

#[test]
fn replay_metrics_skipped_draw_hits_until_global_keywords_change() {
    use BuildKind::Ordinary;
    let mut rig = Rig::new();
    let mut inputs = drawn_frame();
    measure(&mut rig, &inputs, Ordinary);
    assert_eq!(
        measure(&mut rig, &inputs, Ordinary),
        ReplayMetrics {
            eligible: 1,
            ..Default::default()
        }
    );

    // A draw skipped for lack of slot material leaves global read coverage uncertain.
    inputs.globals = Arc::new(GlobalState {
        keywords: vec!["changed".into()],
        ..Default::default()
    });
    assert_eq!(
        measure(&mut rig, &inputs, Ordinary),
        ReplayMetrics {
            eligible: 1,
            stamp_globals: 1,
            ..Default::default()
        }
    );
}

#[test]
fn replay_metrics_empty_list_hits_after_preceding_global_keywords_change() {
    use BuildKind::Ordinary;
    let mut clipped = list();
    let Record::Draws(empty) = &mut clipped else {
        unreachable!()
    };
    Arc::make_mut(empty).raster.scissor = Some([4096.0, 0.0, 1.0, 1.0]);
    for draws in [list(), clipped] {
        check_empty_list(&draws, Ordinary);
    }
}

fn check_empty_list(draws: &Record, kind: BuildKind) {
    let mut rig = Rig::new();
    let with_keyword = |keyword: &str| {
        frame(vec![
            Record::Globals(Arc::new(GlobalState {
                keywords: vec![keyword.into()],
                ..Default::default()
            })),
            draws.clone(),
        ])
    };
    measure(&mut rig, &with_keyword("initial"), kind);
    assert_eq!(
        measure(&mut rig, &with_keyword("unrelated"), kind),
        ReplayMetrics {
            eligible: 1,
            ..Default::default()
        }
    );
}

fn capture_stamp(rig: &Rig, inputs: &OffscreenFrame) -> ListStamp {
    let env = Env {
        frame: inputs,
        textures: &rig.state.textures,
        meshes: &rig.state.meshes,
        programs: &FxHashMap::default(),
        state_names: 0,
    };
    ListStamp::capture(
        &env,
        &mut Interned::default(),
        (&inputs.records[0], &inputs.globals),
        Vec::new(),
        super::super::list_globals::GlobalReads::All,
    )
    .unwrap()
}

#[test]
fn replay_metrics_stamp_dependencies_are_exclusive_in_original_order() {
    use StampMismatch::{Draws, Globals, Record as RecordKey, StateNames, World};
    let list_shape = StampMismatch::List(ListMismatch::Shape);
    let mut rig = Rig::new();
    let inputs = drawn_frame();
    let stamp = capture_stamp(&rig, &inputs);
    rig.state
        .build(&mut rig.runtime, &rig.arena, &frame(vec![]))
        .unwrap();
    let updated = capture_stamp(&rig, &inputs);
    let mut world_changed = inputs.clone();
    world_changed.undeclared_textures.d2 = Some(TextureId(999));
    let mut draws_changed = world_changed.clone();
    draws_changed.renderers.get_mut(&RENDERER).unwrap().layer = 1;
    let globals = GlobalState {
        keywords: vec!["changed".into()],
        ..Default::default()
    };
    let same = &inputs.records[0];
    let mut changed = same.clone();
    let Record::Draws(draws) = &mut changed else {
        unreachable!()
    };
    Arc::make_mut(draws).raster.coverage_alpha = true;
    let initial = &*inputs.globals;
    let cases = [
        (
            &stamp,
            1,
            &draws_changed,
            &changed,
            &globals,
            Err(list_shape),
        ),
        (&stamp, 1, &draws_changed, same, &globals, Err(Globals)),
        (&stamp, 1, &draws_changed, same, initial, Err(StateNames)),
        (&stamp, 0, &draws_changed, same, initial, Err(RecordKey)),
        (&updated, 0, &draws_changed, same, initial, Err(Draws)),
        (&updated, 0, &world_changed, same, initial, Err(World)),
        (&updated, 0, &inputs, same, initial, Ok(Verdict::Exact)),
    ];
    let env = Env {
        frame: &inputs,
        textures: &rig.state.textures,
        meshes: &rig.state.meshes,
        programs: &FxHashMap::default(),
        state_names: 0,
    };
    for (stamp, state_names, frame, record, globals, expected) in cases {
        assert_stamp(
            stamp,
            &Env {
                frame,
                state_names,
                ..env
            },
            (record, globals),
            expected,
        );
    }
}

fn assert_stamp(
    stamp: &ListStamp,
    env: &Env<'_>,
    inputs: (&Record, &GlobalState),
    expected: Result<Verdict, StampMismatch>,
) {
    assert_eq!(
        stamp.validate(env, &mut Interned::default(), inputs),
        expected
    );
}

fn retained(rig: &Rig) -> usize {
    rig.state.lists.retained_entries()
}

#[test]
fn replay_metrics_alternating_kinds_keep_one_book_each_and_never_grow() {
    use BuildKind::{Ordinary, Sync};
    let mut rig = Rig::new();
    let ordinary = frame(vec![
        list(),
        Record::Globals(Arc::default()),
        list(),
        list(),
    ]);
    let sync = frame(vec![Record::Globals(Arc::default()), list()]);
    let records = ordinary.records.len() + sync.records.len();
    for round in 0..10 {
        measure(&mut rig, &ordinary, Ordinary);
        // A sync publication does not displace the ordinary lists, so both books are full.
        measure(&mut rig, &sync, Sync);
        let held = retained(&rig);
        assert!(held <= records, "round {round}: {held} entries");
        assert_eq!(held, 3 + 1, "round {round}");
    }
    assert_eq!(
        measure(&mut rig, &ordinary, Ordinary),
        ReplayMetrics {
            eligible: 3,
            ..Default::default()
        }
    );
    assert_eq!(
        measure(&mut rig, &sync, Sync),
        ReplayMetrics {
            eligible: 1,
            ..Default::default()
        }
    );
}

/// A frame whose one list draws the renderer with `tint` in the draw's values and in the list's.
fn tinted_frame(tint: f32) -> OffscreenFrame {
    let mut inputs = drawn_frame();
    let Record::Draws(list) = &mut inputs.records[0] else {
        unreachable!()
    };
    let list = Arc::make_mut(list);
    Arc::make_mut(&mut list.draws[0].per_draw)
        .values
        .set("_Tint", PropertyValue::Float(tint));
    let mut values = PropertyLayer::default();
    values.values.set("_Fade", PropertyValue::Float(tint));
    list.values = Arc::new(values);
    inputs
}

fn two_draws(inputs: &mut OffscreenFrame) {
    let Record::Draws(list) = &mut inputs.records[0] else {
        unreachable!()
    };
    let list = Arc::make_mut(list);
    let mut second = list.draws[0].clone();
    second.pass = PassSelector::Index(1).into();
    list.draws.push(second);
}

/// What the stamp of `held` says of the list `edit` makes of the same frame's list.
fn list_verdict(
    held: &OffscreenFrame,
    edit: impl FnOnce(&mut DrawList),
) -> Result<Verdict, StampMismatch> {
    let mut rig = Rig::new();
    rig.state
        .build(&mut rig.runtime, &rig.arena, &frame(vec![]))
        .unwrap();
    let stamp = capture_stamp(&rig, held);
    let mut record = held.records[0].clone();
    let Record::Draws(list) = &mut record else {
        unreachable!()
    };
    edit(Arc::make_mut(list));
    let env = Env {
        frame: held,
        textures: &rig.state.textures,
        meshes: &rig.state.meshes,
        programs: &FxHashMap::default(),
        state_names: 0,
    };
    stamp.validate(&env, &mut Interned::default(), (&record, &held.globals))
}

fn list_miss(why: ListMismatch) -> Result<Verdict, StampMismatch> {
    Err(StampMismatch::List(why))
}

/// A named change to a retained list.
type ListEdit = (&'static str, fn(&mut DrawList));

#[test]
fn replay_metrics_list_miss_is_shape_when_the_list_or_its_draw_count_differs() {
    let mut held = tinted_frame(0.0);
    two_draws(&mut held);
    assert_eq!(list_verdict(&held, |_| {}), Ok(Verdict::Exact));
    let edits: [ListEdit; 5] = [
        ("target", |list| list.target = Attachments::default()),
        ("raster", |list| list.raster.coverage_alpha = true),
        ("front face", |list| list.front_face = wgpu::FrontFace::Cw),
        ("draw count", |list| {
            list.draws.pop();
        }),
        ("camera ui", |list| {
            list.camera_ui = Some(CameraUiDraw {
                camera: (1, 2, 3),
                canvas_layer: 0,
                image: None,
            });
        }),
    ];
    for (name, edit) in edits {
        assert_eq!(
            list_verdict(&held, edit),
            list_miss(ListMismatch::Shape),
            "{name}"
        );
    }
}

#[test]
fn replay_metrics_list_miss_is_draws_when_a_draw_differs_in_what_it_draws() {
    let mut held = tinted_frame(0.0);
    two_draws(&mut held);
    let edits: [ListEdit; 5] = [
        ("instances", |list| {
            list.draws[1].instances = Instances::Count(2);
        }),
        ("pass", |list| {
            list.draws[1].pass = PassSelector::Index(3).into();
        }),
        ("slot", |list| list.draws[0].slot = 1),
        ("material", |list| {
            list.draws[0].material = Some(MaterialId(4));
        }),
        ("order", |list| list.draws.swap(0, 1)),
    ];
    for (name, edit) in edits {
        assert_eq!(
            list_verdict(&held, edit),
            list_miss(ListMismatch::Draws),
            "{name}"
        );
    }
}

#[test]
fn replay_metrics_list_miss_is_values_when_only_values_other_than_constants_changed() {
    let held = tinted_frame(0.0);
    let edits: [ListEdit; 2] = [
        ("per-draw value", |list| {
            Arc::make_mut(&mut list.draws[0].per_draw)
                .values
                .set("_Tint", PropertyValue::Float(1.0));
        }),
        ("list value", |list| {
            let mut values = PropertyLayer::default();
            values.values.set("_Fade", PropertyValue::Float(1.0));
            list.values = Arc::new(values);
        }),
    ];
    for (name, edit) in edits {
        assert_eq!(
            list_verdict(&held, edit),
            list_miss(ListMismatch::Values),
            "{name}"
        );
    }
}

#[test]
fn a_publication_retires_the_lists_it_replaces_and_nothing_else() {
    use BuildKind::Ordinary;
    let mut rig = Rig::new();
    let inputs = frame(vec![list()]);
    measure(&mut rig, &inputs, Ordinary);
    // The first book held nothing, and a replay takes every entry it keeps.
    assert_eq!(rig.state.lists.retired_batches(), 0);
    measure(&mut rig, &inputs, Ordinary);
    assert_eq!(rig.state.lists.retired_batches(), 0);
    // An empty publication replaces the list, which goes to the freeing thread.
    measure(&mut rig, &frame(vec![]), Ordinary);
    assert_eq!(rig.state.lists.retired_batches(), 1);
}
