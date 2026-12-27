use rustc_hash::FxHashMap;
use std::cell::Cell;
use std::sync::Arc;

use super::super::frame::{CameraUiDraw, DrawList, DrawRaster, Instances, ListDraw, Renderer};
use super::super::list_stamp::{Env, Interned, ListMismatch, ListStamp, StampMismatch, Verdict};
use super::super::{BuildKind, BuildOffer, ReplayMetrics};
use super::{Attachment, Attachments, OffscreenFrame, Record, Rig, SCREEN, target};
use crate::ids::{MaterialId, MeshId, RendererId};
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
        globals: Arc::new(crate::unity::offscreen::frame::GlobalState {
            revision: 1,
            ..Default::default()
        }),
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
        counts.stamp_globals,
        counts.stamp_globals_reads
            + counts.stamp_globals_rest
            + counts.stamp_globals_no_plan
            + counts.stamp_globals_repack
            + counts.stamp_globals_effects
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

const RENDERER: RendererId = RendererId(7);

fn drawn_frame() -> OffscreenFrame {
    let mut inputs = frame(vec![list()]);
    inputs.renderers.insert(
        RENDERER,
        Renderer {
            revision: 1,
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
            global_diffs: 1,
            ..Default::default()
        }
    );
    assert_eq!(
        measure(&mut rig, &sync, Sync),
        ReplayMetrics {
            eligible: 1,
            global_diffs: 1,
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
