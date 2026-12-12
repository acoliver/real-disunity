//! A repeated build replays each draw list whose inputs and place in the frame are unchanged, whole:
//! its packed constants, bind groups, pipelines and draw calls come from the build before, and no
//! draw of it is visited. A list with any changed input is built from its inputs, and the output
//! equals that of a cold build.

use std::sync::Arc;

use worldrunner_render_post::contracts::TypedWork;
use worldrunner_render_program::ids::{MaterialId, RendererId, TextureId};
use worldrunner_render_program::layers::PropertyLayer;
use worldrunner_render_program::properties::PropertyValue;
use worldrunner_render_program::unity::offscreen::BuildMetrics;
use worldrunner_render_program::unity::offscreen::frame::{
    Clear, DrawList, DrawRaster, GlobalState, Instances, ListDraw, OffscreenFrame, Record,
};
use worldrunner_render_program::unity::shader::PassSelector;

use super::super::camera::{TARGET, alpha};
use super::super::lists::whole;
use super::super::rig::{Rig, layer};
use super::{OTHER, SEPARATE_MESH, noop, put_albedo, set_separate_mesh, with_state_read};

const VIEW_TINT: [f32; 4] = [0.9, 0.8, 0.1, 1.0];
const PLACE: [f32; 4] = [0.25, 1.0, 0.0, 0.0];

fn item(renderer: u64, pass: PassSelector) -> ListDraw {
    ListDraw {
        renderer: RendererId(renderer),
        slot: 0,
        material: None,
        pass,
        instances: Instances::Count(1),
        per_draw: PropertyLayer::default(),
    }
}

fn list(target: TextureId, view: &Arc<PropertyLayer>, draws: Vec<ListDraw>) -> Record {
    Record::Draws(Arc::new(DrawList {
        camera_ui: None,
        raster: DrawRaster::default(),
        target: whole(target),
        values: Arc::clone(view),
        front_face: wgpu::FrontFace::Cw,
        draws,
    }))
}

fn masked(mask: f32) -> Arc<GlobalState> {
    let mut state = GlobalState::default();
    state
        .values
        .values
        .set("_FrameColorMask", PropertyValue::Float(mask));
    Arc::new(state)
}

/// The records of the frame, built anew as a mapper builds them every update: a list that draws
/// renderer 1 under a color mask of `mask`, one that draws renderer 2 into the other target under
/// a view of its own, and one that draws renderer 3 under the frame's globals. Renderers 1 and 3
/// share one view.
fn records(frame: &OffscreenFrame, mask: f32, second_view: [f32; 4]) -> Vec<Record> {
    let shared = Arc::new(PropertyLayer::default());
    let own = Arc::new(layer(&[("_Tint", second_view)]));
    vec![
        Record::Globals(masked(mask)),
        list(TARGET, &shared, vec![item(1, alpha())]),
        Record::Globals(Arc::clone(&frame.globals)),
        list(OTHER, &own, vec![item(2, PassSelector::Index(1))]),
        list(TARGET, &shared, vec![item(3, alpha())]),
    ]
}

/// The two-pass frame as lists, with a third renderer and a material of its own for each.
fn lists_frame(rig: &mut Rig) -> OffscreenFrame {
    let mut frame = with_state_read(rig);
    let mut third = frame.renderers[&RendererId(1)].clone();
    third.per_draw = layer(&[("_Place", PLACE)]);
    third.materials = vec![MaterialId(3)].into();
    frame.renderers.insert(RendererId(3), third);
    let material = frame.materials[&MaterialId(1)].clone();
    frame.materials.insert(MaterialId(3), material);
    for (id, tint) in [
        (1, [0.5, 0.0, 0.0, 1.0]),
        (2, [0.0, 0.5, 0.0, 1.0]),
        (3, [0.0, 0.0, 0.5, 1.0]),
    ] {
        let held = frame.materials.get_mut(&MaterialId(id)).unwrap();
        held.properties
            .values
            .set("_Tint", PropertyValue::Vector(tint));
    }
    frame.records = records(&frame, 15.0, VIEW_TINT);
    frame
}

/// What one build did, from the runtime's counters and the build's metrics.
#[derive(Debug, PartialEq, Eq)]
struct Outcome {
    replayed: u64,
    built: u64,
    draws: u64,
    rebuilt_draws: usize,
    packed: u64,
    selected: u64,
}

fn build(rig: &mut Rig, frame: &OffscreenFrame) -> Outcome {
    let before = rig.runtime.stats();
    let metrics = BuildMetrics::default();
    let operations = rig
        .state
        .build_measured(&mut rig.runtime, &rig.arena, frame, Some(&metrics))
        .unwrap();
    drop(operations);
    let after = rig.runtime.stats();
    Outcome {
        replayed: after.lists_replayed - before.lists_replayed,
        built: after.lists_built - before.lists_built,
        draws: after.draws_replayed - before.draws_replayed,
        rebuilt_draws: metrics.draws_rebuilt.get(),
        packed: after.blocks_packed - before.blocks_packed,
        selected: after.plans_selected - before.plans_selected,
    }
}

fn rebuilt(lists: u64) -> Outcome {
    Outcome {
        replayed: 3 - lists,
        built: lists,
        draws: 3 - lists,
        rebuilt_draws: usize::try_from(lists).unwrap(),
        packed: 0,
        selected: 0,
    }
}

/// Builds the frame once to warm the rig, and checks that the build planned all three draws.
fn warmed(rig: &mut Rig, frame: &OffscreenFrame) {
    let cold = build(rig, frame);
    assert_eq!((cold.replayed, cold.draws), (0, 0), "{cold:?}");
    assert_eq!(cold.rebuilt_draws, 3, "{cold:?}");
}

fn uploads(rig: &mut Rig, frame: &OffscreenFrame) -> Vec<Vec<u8>> {
    let operations = rig.build(frame).unwrap();
    operations
        .operations()
        .iter()
        .filter_map(|op| match &op.work {
            TypedWork::Upload { bytes, .. } => Some(bytes.clone()),
            _ => None,
        })
        .collect()
}

fn draw_calls(rig: &mut Rig, frame: &OffscreenFrame) -> Vec<String> {
    let operations = rig.build(frame).unwrap();
    operations
        .operations()
        .iter()
        .filter_map(|op| match &op.work {
            TypedWork::Draws { draws, .. } => Some(format!("{draws:?}")),
            _ => None,
        })
        .collect()
}

/// The uploads a cold rig builds for `frame` after `prepare` set up what the frame's rig changed.
fn cold_uploads(frame: &OffscreenFrame, prepare: impl FnOnce(&mut Rig)) -> Vec<Vec<u8>> {
    let mut cold = noop();
    lists_frame(&mut cold);
    prepare(&mut cold);
    uploads(&mut cold, frame)
}

fn no_change(_: &mut Rig) {}

/// Warms a rig with the frame, applies `change` to the frame and the rig, and checks that exactly
/// `lists` lists were built again and the uploads equal a cold build's.
fn changes(change: impl Fn(&mut Rig, &mut OffscreenFrame), lists: u64, prepare: impl Fn(&mut Rig)) {
    let mut rig = noop();
    let mut frame = lists_frame(&mut rig);
    warmed(&mut rig, &frame);
    frame.records = records(&frame, 15.0, VIEW_TINT);
    change(&mut rig, &mut frame);
    let warm = build(&mut rig, &frame);
    assert_eq!(warm.built, lists, "{warm:?}");
    assert_eq!(warm.replayed, 3 - lists, "{warm:?}");
    assert_eq!(warm.draws, 3 - lists, "{warm:?}");
    assert_eq!(warm.rebuilt_draws, usize::try_from(lists).unwrap());
    assert_eq!(uploads(&mut rig, &frame), cold_uploads(&frame, prepare));
}

#[test]
fn an_unchanged_second_build_replays_every_list_and_plans_no_draw() {
    let mut rig = noop();
    let mut frame = lists_frame(&mut rig);
    warmed(&mut rig, &frame);
    let first_uploads = uploads(&mut rig, &frame);
    let first_calls = draw_calls(&mut rig, &frame);
    frame.records = records(&frame, 15.0, VIEW_TINT);
    assert_eq!(build(&mut rig, &frame), rebuilt(0));
    frame.records = records(&frame, 15.0, VIEW_TINT);
    assert_eq!(uploads(&mut rig, &frame), first_uploads);
    assert_eq!(draw_calls(&mut rig, &frame), first_calls);
    assert_eq!(uploads(&mut rig, &frame), cold_uploads(&frame, no_change));
}

#[test]
fn a_third_build_replays_again_after_a_second_that_replayed() {
    let mut rig = noop();
    let mut frame = lists_frame(&mut rig);
    warmed(&mut rig, &frame);
    for _ in 0..2 {
        frame.records = records(&frame, 15.0, VIEW_TINT);
        assert_eq!(build(&mut rig, &frame), rebuilt(0));
    }
}

#[test]
fn a_changed_material_property_rebuilds_only_the_list_that_draws_it() {
    changes(
        |_, frame| {
            frame
                .materials
                .get_mut(&MaterialId(3))
                .unwrap()
                .properties
                .values
                .set("_Tint", PropertyValue::Vector([0.25, 0.25, 0.25, 1.0]));
        },
        1,
        no_change,
    );
}

#[test]
fn a_replaced_mesh_rebuilds_only_the_list_that_draws_it() {
    changes(
        |rig, _| set_separate_mesh(rig, 0.25),
        1,
        |cold| set_separate_mesh(cold, 0.25),
    );
}

#[test]
fn a_renderer_that_names_another_mesh_rebuilds_only_its_list() {
    changes(
        |_, frame| {
            frame.renderers.get_mut(&RendererId(3)).unwrap().mesh = SEPARATE_MESH;
        },
        1,
        no_change,
    );
}

#[test]
fn a_moved_renderer_rebuilds_only_its_list() {
    changes(
        |_, frame| {
            frame
                .renderers
                .get_mut(&RendererId(3))
                .unwrap()
                .per_draw
                .values
                .set("_Place", PropertyValue::Vector([0.5, 1.0, 0.0, 0.0]));
        },
        1,
        no_change,
    );
}

#[test]
fn a_changed_global_rebuilds_only_the_lists_in_force_of_it() {
    changes(
        |_, frame| frame.records = records(frame, 0.0, VIEW_TINT),
        1,
        no_change,
    );
}

#[test]
fn a_changed_view_rebuilds_only_the_list_that_carries_it() {
    changes(
        |_, frame| frame.records = records(frame, 15.0, [0.1, 0.2, 0.3, 1.0]),
        1,
        no_change,
    );
}

#[test]
fn a_resized_target_rebuilds_only_the_lists_that_draw_into_it() {
    changes(
        |_, frame| {
            let target = frame
                .render_textures
                .iter_mut()
                .find(|spec| spec.id == OTHER)
                .unwrap();
            target.size = [12, 8];
        },
        1,
        no_change,
    );
}

#[test]
fn a_texture_upload_rebuilds_only_the_list_that_samples_it() {
    let mut rig = noop();
    let mut frame = lists_frame(&mut rig);
    warmed(&mut rig, &frame);
    put_albedo(&mut rig, 64);
    frame.records = records(&frame, 15.0, VIEW_TINT);
    let uploaded = build(&mut rig, &frame);
    assert_eq!((uploaded.built, uploaded.replayed), (1, 2), "{uploaded:?}");
    let cold = cold_uploads(&frame, |cold| put_albedo(cold, 64));
    assert_eq!(uploads(&mut rig, &frame), cold);
    frame.records = records(&frame, 15.0, VIEW_TINT);
    assert_eq!(build(&mut rig, &frame), rebuilt(0));
}

#[test]
fn a_list_whose_constants_shared_a_slice_of_another_rebuilds_with_it() {
    let mut rig = noop();
    let mut frame = lists_frame(&mut rig);
    // Materials 1 and 3 pack equal bytes, so the third list takes the slice the first placed.
    let tint = frame.materials[&MaterialId(1)].properties.values.clone();
    frame
        .materials
        .get_mut(&MaterialId(3))
        .unwrap()
        .properties
        .values = tint;
    warmed(&mut rig, &frame);
    frame
        .materials
        .get_mut(&MaterialId(1))
        .unwrap()
        .properties
        .values
        .set("_Tint", PropertyValue::Vector([0.75, 0.75, 0.0, 1.0]));
    frame.records = records(&frame, 15.0, VIEW_TINT);
    let warm = build(&mut rig, &frame);
    assert_eq!((warm.built, warm.replayed), (2, 1), "{warm:?}");
    assert_eq!(uploads(&mut rig, &frame), cold_uploads(&frame, no_change));
}

#[test]
fn lists_after_a_list_that_moves_their_constants_rebuild_and_match_a_cold_build() {
    let mut rig = noop();
    let mut frame = lists_frame(&mut rig);
    warmed(&mut rig, &frame);
    let mut records = records(&frame, 15.0, VIEW_TINT);
    let Record::Draws(first) = &records[1] else {
        unreachable!("the second record is the first list");
    };
    let mut grown = (**first).clone();
    grown.draws.push(item(3, alpha()));
    records[1] = Record::Draws(Arc::new(grown));
    frame.records = records;
    let moved = build(&mut rig, &frame);
    assert_eq!((moved.built, moved.replayed), (3, 0), "{moved:?}");
    assert_eq!(uploads(&mut rig, &frame), cold_uploads(&frame, no_change));
}

/// The frame's last list with `count` draws of renderer 3, each with a place of its own so that
/// each packs constants of its own.
fn crowded(frame: &OffscreenFrame, count: u16) -> Vec<Record> {
    let mut records = records(frame, 15.0, VIEW_TINT);
    let Record::Draws(last) = &records[4] else {
        unreachable!("the last record is a list");
    };
    let mut crowd = (**last).clone();
    crowd.draws = (0..count)
        .map(|at| ListDraw {
            per_draw: layer(&[("_Place", [0.25, 1.0, f32::from(at) * 0.01, 0.0])]),
            ..item(3, alpha())
        })
        .collect();
    records[4] = Record::Draws(Arc::new(crowd));
    records
}

#[test]
fn constants_that_outgrow_their_buffer_rebuild_every_list_once_and_the_next_build_replays_them() {
    let mut rig = noop();
    let mut frame = lists_frame(&mut rig);
    warmed(&mut rig, &frame);
    frame.records = crowded(&frame, 80);
    let grown = build(&mut rig, &frame);
    assert_eq!((grown.replayed, grown.built), (0, 3), "{grown:?}");
    assert_eq!(uploads(&mut rig, &frame), cold_uploads(&frame, no_change));
    frame.records = crowded(&frame, 80);
    let next = build(&mut rig, &frame);
    assert_eq!((next.replayed, next.built), (3, 0), "{next:?}");
}

/// The records with a clear of both targets first, so that each frame starts from the same
/// texels and what it draws is the whole of its image. Without it a texel an earlier frame drew
/// stays, which every build keeps, replayed or not.
fn cleared(records: Vec<Record>) -> Vec<Record> {
    let clear = |texture| Record::Clear {
        target: whole(texture),
        clear: Clear {
            color: Some([0.0; 4]),
            depth: None,
            stencil: None,
        },
    };
    [clear(TARGET), clear(OTHER)]
        .into_iter()
        .chain(records)
        .collect()
}

fn image(rig: &mut Rig, frame: &OffscreenFrame) -> Vec<Vec<u8>> {
    rig.run(frame, &[(TARGET, 0, 0), (OTHER, 0, 0)]).unwrap()
}

#[test]
fn a_frame_drawn_from_replayed_lists_has_the_texels_of_one_drawn_from_rebuilt_lists() {
    let mut rig = Rig::new();
    let mut frame = lists_frame(&mut rig);
    frame.records = cleared(records(&frame, 15.0, VIEW_TINT));
    let first = image(&mut rig, &frame);
    assert!(first[0].iter().any(|byte| *byte != 0), "something is drawn");
    frame.records = cleared(records(&frame, 15.0, VIEW_TINT));
    let before = rig.runtime.stats();
    let replayed = image(&mut rig, &frame);
    assert_eq!(
        rig.runtime.stats().lists_replayed - before.lists_replayed,
        3
    );
    assert_eq!(replayed, first);

    let mut cold = Rig::new();
    lists_frame(&mut cold);
    assert_eq!(image(&mut cold, &frame), first);

    // One list rebuilt and two replayed draw what a cold build of the changed frame draws.
    frame.records = cleared(records(&frame, 0.0, VIEW_TINT));
    let before = rig.runtime.stats();
    let mixed = image(&mut rig, &frame);
    let after = rig.runtime.stats();
    assert_eq!(
        (
            after.lists_replayed - before.lists_replayed,
            after.lists_built - before.lists_built
        ),
        (2, 1)
    );
    let mut fresh = Rig::new();
    lists_frame(&mut fresh);
    assert_eq!(mixed, image(&mut fresh, &frame));
    assert_ne!(mixed[0], first[0], "the color mask changed what is drawn");
}
