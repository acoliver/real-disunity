//! A repeated build replays each draw list whose inputs and place in the frame are unchanged, whole:
//! its packed constants, bind groups, pipelines and draw calls come from the build before, and no
//! draw of it is visited. A list with any changed input is built from its inputs, and the output
//! equals that of a cold build.

use std::sync::Arc;

use worldrunner_render_post::contracts::TypedWork;
use worldrunner_render_program::ids::{MaterialId, RendererId, ShaderId, TextureId};
use worldrunner_render_program::layers::PropertyLayer;
use worldrunner_render_program::properties::PropertyValue;
use worldrunner_render_program::unity::offscreen::frame::{
    Clear, DrawList, DrawRaster, GlobalState, Instances, ListDraw, OffscreenFrame, Record,
};
use worldrunner_render_program::unity::offscreen::{BuildMetrics, ListDraws, OffscreenOperations};
use worldrunner_render_program::unity::shader::PassSelector;

use super::super::camera::{CAMERA, TARGET, alpha};
use super::super::lists::whole;
use super::super::rig::{Rig, layer};
use super::{OTHER, SEPARATE_MESH, noop, put_albedo, set_separate_mesh, with_state_read};

#[path = "retained_shift.rs"]
mod shift;

#[path = "retained_effects.rs"]
mod effects;

#[path = "retained_stable.rs"]
mod stable;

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
    planned_draws: usize,
    planned_records: usize,
    reused_records: usize,
    packed: u64,
    selected: u64,
}

fn build(rig: &mut Rig, frame: &OffscreenFrame) -> Outcome {
    build_inspecting(rig, frame, |_| {})
}

/// Builds the frame, lets `inspect` read the operations of that very build, and reports the
/// outcome.
fn build_inspecting(
    rig: &mut Rig,
    frame: &OffscreenFrame,
    inspect: impl FnOnce(&OffscreenOperations),
) -> Outcome {
    let before = rig.runtime.stats();
    let metrics = BuildMetrics::default();
    let operations = rig
        .state
        .build_measured(&mut rig.runtime, &rig.arena, frame, Some(&metrics))
        .unwrap();
    inspect(&operations);
    drop(operations);
    let after = rig.runtime.stats();
    Outcome {
        replayed: after.lists_replayed - before.lists_replayed,
        built: after.lists_built - before.lists_built,
        draws: after.draws_replayed - before.draws_replayed,
        planned_draws: metrics.draws_planned.get(),
        planned_records: metrics.records_planned.get(),
        reused_records: metrics.records_reused.get(),
        packed: after.blocks_packed - before.blocks_packed,
        selected: after.plans_selected - before.plans_selected,
    }
}

fn rebuilt(lists: u64) -> Outcome {
    Outcome {
        replayed: 3 - lists,
        built: lists,
        draws: 3 - lists,
        planned_draws: usize::try_from(lists).unwrap(),
        // The two globals records are always planned, and a replayed list is a reused record.
        planned_records: usize::try_from(2 + lists).unwrap(),
        reused_records: usize::try_from(3 - lists).unwrap(),
        packed: 0,
        selected: 0,
    }
}

/// Builds the frame once to warm the rig, and checks that the build planned all three draws.
fn warmed(rig: &mut Rig, frame: &OffscreenFrame) {
    let cold = build(rig, frame);
    assert_eq!((cold.replayed, cold.draws), (0, 0), "{cold:?}");
    assert_eq!(cold.planned_draws, 3, "{cold:?}");
    assert_eq!(cold.reused_records, 0, "{cold:?}");
}

fn uploads(rig: &mut Rig, frame: &OffscreenFrame) -> Vec<Vec<u8>> {
    upload_bytes(&rig.build(frame).unwrap())
}

fn upload_bytes(operations: &OffscreenOperations) -> Vec<Vec<u8>> {
    operations
        .operations()
        .iter()
        .filter_map(|op| match &op.work {
            TypedWork::Upload { bytes, .. } => Some(bytes.clone()),
            _ => None,
        })
        .collect()
}

/// One build's outcome with what its operations held, read from the very build the outcome counts
/// and not from a build after it, which replays whatever the first one planned.
struct Measured {
    outcome: Outcome,
    uploads: Vec<Vec<u8>>,
    programs: usize,
    lists: Vec<ListDraws>,
}

fn measured(rig: &mut Rig, frame: &OffscreenFrame) -> Measured {
    let mut held = None;
    let outcome = build_inspecting(rig, frame, |operations| {
        held = Some((
            upload_bytes(operations),
            operations.programs_built(),
            operations.list_draws(),
        ));
    });
    let (uploads, programs, lists) = held.expect("the build was inspected");
    Measured {
        outcome,
        uploads,
        programs,
        lists,
    }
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
    let transition = measured(&mut rig, &frame);
    assert_eq!(transition.uploads, cold_uploads(&frame, &prepare));
    let warm = transition.outcome;
    assert_eq!(warm.built, lists, "{warm:?}");
    assert_eq!(warm.replayed, 3 - lists, "{warm:?}");
    assert_eq!(warm.draws, 3 - lists, "{warm:?}");
    assert_eq!(warm.planned_draws, usize::try_from(lists).unwrap());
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
    let transition = measured(&mut rig, &frame);
    let uploaded = transition.outcome;
    assert_eq!((uploaded.built, uploaded.replayed), (1, 2), "{uploaded:?}");
    let cold = cold_uploads(&frame, |cold| put_albedo(cold, 64));
    assert_eq!(transition.uploads, cold);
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
    let transition = measured(&mut rig, &frame);
    let warm = transition.outcome;
    assert_eq!((warm.built, warm.replayed), (2, 1), "{warm:?}");
    assert_eq!(transition.uploads, cold_uploads(&frame, no_change));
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
    let transition = measured(&mut rig, &frame);
    let moved = transition.outcome;
    assert_eq!((moved.built, moved.replayed), (3, 0), "{moved:?}");
    assert_eq!(transition.uploads, cold_uploads(&frame, no_change));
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
    let transition = measured(&mut rig, &frame);
    let grown = transition.outcome;
    assert_eq!((grown.replayed, grown.built), (0, 3), "{grown:?}");
    assert_eq!(transition.uploads, cold_uploads(&frame, no_change));
    assert_eq!(uploads(&mut rig, &frame), cold_uploads(&frame, no_change));
    frame.records = crowded(&frame, 80);
    let next = build(&mut rig, &frame);
    assert_eq!((next.replayed, next.built), (3, 0), "{next:?}");
}

/// A second shader holding the passes of the first, so that a draw of it needs a program the
/// build has not made.
fn second_program(rig: &mut Rig) {
    use worldrunner_render_program::unity::shader::ProgramShader;
    use worldrunner_render_program::unity::synthetic::shaders::camera_passes;

    let synthetic = camera_passes();
    rig.state.add_shader(
        ShaderId(2),
        ProgramShader::new(synthetic.shader, synthetic.chunks).unwrap(),
    );
}

/// Renderer 4 and material 4, which draw renderer 3's way with the second shader.
fn with_second_program(rig: &mut Rig, frame: &mut OffscreenFrame) {
    second_program(rig);
    let mut material = frame.materials[&MaterialId(3)].clone();
    material.shader = Some(ShaderId(2));
    frame.materials.insert(MaterialId(4), material);
    let mut renderer = frame.renderers[&RendererId(3)].clone();
    renderer.materials = vec![MaterialId(4)].into();
    frame.renderers.insert(RendererId(4), renderer);
}

/// Changes the frame's last list, the one that draws renderer 3.
fn edit_last(records: &mut [Record], edit: impl FnOnce(&mut DrawList)) {
    let Record::Draws(last) = &mut records[4] else {
        unreachable!("the last record is a list");
    };
    edit(Arc::make_mut(last));
}

#[test]
fn a_build_that_retries_over_grown_constants_counts_the_program_its_first_attempt_made() {
    let mut rig = noop();
    let mut frame = lists_frame(&mut rig);
    with_second_program(&mut rig, &mut frame);
    warmed(&mut rig, &frame);
    frame.records = crowded(&frame, 80);
    edit_last(&mut frame.records, |list| list.draws.push(item(4, alpha())));
    let grown = measured(&mut rig, &frame);
    assert_eq!(
        (grown.outcome.replayed, grown.outcome.built),
        (0, 3),
        "{:?}",
        grown.outcome
    );
    assert_eq!(
        grown.programs, 1,
        "the one program no earlier build had made"
    );

    let mut cold = noop();
    lists_frame(&mut cold);
    second_program(&mut cold);
    let fresh = measured(&mut cold, &frame);
    assert_eq!(grown.lists.len(), 3, "{:?}", grown.lists);
    assert_eq!(grown.lists[2].drawn, 81, "{:?}", grown.lists);
    assert_eq!(grown.lists, fresh.lists, "the lists of the attempt kept");
    assert_eq!(grown.uploads, fresh.uploads);
}

/// Which input of a draw carries the `_Tint` a test changes.
#[derive(Clone, Copy, Debug)]
enum Level {
    Material,
    Renderer,
    View,
    Globals,
    Item,
}

/// The frame with `_Tint` set to a vector whose first component is `x`, at `level` for the last
/// list's draw and nowhere above it, and the records built anew.
fn tinted(frame: &mut OffscreenFrame, level: Level, x: f32) {
    let tint = [x, 0.0, 0.5, 1.0];
    let value = PropertyValue::Vector(tint);
    match level {
        Level::Material => {
            let material = frame.materials.get_mut(&MaterialId(3)).unwrap();
            material.properties.values.set("_Tint", value);
        }
        Level::Renderer => {
            let renderer = frame.renderers.get_mut(&RendererId(3)).unwrap();
            renderer.per_draw.values.set("_Tint", value);
        }
        Level::Globals => {
            // The material no longer sets a tint, so the one the globals hold is the draw's.
            let material = frame.materials.get_mut(&MaterialId(3)).unwrap();
            material.properties = PropertyLayer::default();
            Arc::make_mut(&mut frame.globals)
                .values
                .values
                .set("_Tint", value);
        }
        Level::View | Level::Item => {}
    }
    let mut records = records(frame, 15.0, VIEW_TINT);
    match level {
        Level::View => edit_last(&mut records, |list| {
            list.values = Arc::new(layer(&[("_Tint", tint)]));
        }),
        Level::Item => edit_last(&mut records, |list| {
            list.draws[0].per_draw = layer(&[("_Tint", tint)]);
        }),
        _ => {}
    }
    frame.records = records;
}

/// Warms a rig with a tint of +0.0 in the first component, edits only its sign, and checks that
/// the build after the edit makes the list that reads it again, or for a value the globals hold
/// packs its constants again, and uploads the bits of a cold build.
fn sign_of_zero_edit(level: Level) {
    let mut rig = noop();
    let mut frame = lists_frame(&mut rig);
    tinted(&mut frame, level, 0.0);
    warmed(&mut rig, &frame);
    let positive = cold_uploads(&frame, no_change);
    tinted(&mut frame, level, -0.0);
    let negative = cold_uploads(&frame, no_change);
    assert_ne!(positive, negative, "{level:?}: the sign reaches the upload");
    let transition = measured(&mut rig, &frame);
    let warm = transition.outcome;
    if matches!(level, Level::Globals) {
        assert_eq!((warm.built, warm.planned_draws), (0, 0), "{warm:?}");
        assert!(warm.packed >= 1, "{warm:?}");
    } else {
        assert!(warm.built >= 1, "{level:?}: {warm:?}");
    }
    assert_eq!(warm.built + warm.replayed, 3, "{level:?}: {warm:?}");
    assert_eq!(transition.uploads, negative, "{level:?}: {warm:?}");
}

#[test]
fn a_sign_only_edit_of_a_material_value_rebuilds_with_the_cold_bits() {
    sign_of_zero_edit(Level::Material);
}

#[test]
fn a_sign_only_edit_of_a_renderer_value_rebuilds_with_the_cold_bits() {
    sign_of_zero_edit(Level::Renderer);
}

#[test]
fn a_sign_only_edit_of_a_view_value_rebuilds_with_the_cold_bits() {
    sign_of_zero_edit(Level::View);
}

#[test]
fn a_sign_only_edit_of_a_global_value_rebuilds_with_the_cold_bits() {
    sign_of_zero_edit(Level::Globals);
}

#[test]
fn a_sign_only_edit_of_a_list_item_value_rebuilds_with_the_cold_bits() {
    sign_of_zero_edit(Level::Item);
}

/// Two lists into different targets, whose renderers 1 and 3 draw the one mesh with one shader
/// and constants of equal size, with no other list or global between them.
fn sharing_a_mesh() -> Vec<Record> {
    let view = Arc::new(PropertyLayer::default());
    vec![
        list(TARGET, &view, vec![item(1, alpha())]),
        list(OTHER, &view, vec![item(3, alpha())]),
    ]
}

#[test]
fn a_replayed_list_still_reads_the_mesh_another_list_registered_when_that_list_changes_mesh() {
    let mut rig = Rig::new();
    let mut frame = lists_frame(&mut rig);
    frame.records = cleared(sharing_a_mesh());
    let first = image(&mut rig, &frame);
    assert!(
        first
            .iter()
            .all(|bytes| bytes.iter().any(|byte| *byte != 0)),
        "both targets are drawn"
    );

    // The first list now draws another mesh of the same layout; the second list is unchanged and
    // replays, though the build that made it took the mesh from the list the change rebuilt.
    frame.renderers.get_mut(&RendererId(1)).unwrap().mesh = SEPARATE_MESH;
    frame.records = cleared(sharing_a_mesh());
    let before = rig.runtime.stats();
    let mixed = image(&mut rig, &frame);
    let after = rig.runtime.stats();
    assert_eq!(
        (
            after.lists_replayed - before.lists_replayed,
            after.lists_built - before.lists_built
        ),
        (1, 1)
    );
    let mut cold = Rig::new();
    lists_frame(&mut cold);
    assert_eq!(mixed, image(&mut cold, &frame));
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

/// The frame's lists followed by a camera record that draws renderers 1 and 3 into the first
/// target, which no list covers.
fn lists_then_camera(frame: &OffscreenFrame) -> Vec<Record> {
    let mut records = records(frame, 15.0, VIEW_TINT);
    records.push(Record::CameraRender {
        camera: CAMERA,
        target: TARGET,
    });
    records
}

/// What a build with `lists` rebuilt lists does when the frame also holds the camera record: the
/// record is planned and its two draws are planned too, whatever the lists do.
fn beside_camera(lists: u64) -> Outcome {
    let lists_only = rebuilt(lists);
    Outcome {
        planned_draws: lists_only.planned_draws + 2,
        planned_records: lists_only.planned_records + 1,
        ..lists_only
    }
}

#[test]
fn lists_replay_while_a_camera_record_beside_them_plans_its_draws_as_a_cold_build_does() {
    let mut rig = noop();
    let mut frame = lists_frame(&mut rig);
    frame.records = lists_then_camera(&frame);
    let before = rig.runtime.stats();
    let cold = build(&mut rig, &frame);
    let after = rig.runtime.stats();
    assert_eq!((cold.replayed, cold.built), (0, 3), "{cold:?}");
    assert_eq!(
        (cold.planned_draws, cold.reused_records),
        (5, 0),
        "{cold:?}"
    );
    assert_eq!(
        after.plans_selected - before.plans_selected,
        5,
        "3 list draws and 2 camera draws"
    );

    frame.records = lists_then_camera(&frame);
    let before = rig.runtime.stats();
    let warm = build(&mut rig, &frame);
    let after = rig.runtime.stats();
    assert_eq!(
        warm,
        beside_camera(0),
        "every list replays, the camera plans"
    );
    assert_eq!(after.plans_selected - before.plans_selected, 0);
    assert_eq!(
        after.plans_reused - before.plans_reused,
        2,
        "the camera's draws reuse their selections"
    );

    // A moved renderer rebuilds its own list while the other lists replay.
    frame
        .renderers
        .get_mut(&RendererId(3))
        .unwrap()
        .per_draw
        .values
        .set("_Place", PropertyValue::Vector([0.5, 1.0, 0.0, 0.0]));
    frame.records = lists_then_camera(&frame);
    let moved = build(&mut rig, &frame);
    assert_eq!((moved.built, moved.replayed), (1, 2), "{moved:?}");
    assert_eq!(moved.planned_draws, 3, "one list draw and the camera's two");
    let mut fresh = noop();
    lists_frame(&mut fresh);
    assert_eq!(uploads(&mut rig, &frame), uploads(&mut fresh, &frame));
}

#[path = "retained_batches.rs"]
mod batches;

#[path = "retained_incomplete.rs"]
mod incomplete;

#[path = "retained_globals.rs"]
mod globals;

#[path = "retained_publication.rs"]
mod publication;
