//! A list whose only changed inputs are values that its constants read keeps its operation and
//! packs those constants again, wherever the value comes from. A change of anything else a draw
//! reads is planned afresh.

use std::sync::Arc;

use worldrunner_render_program::unity::offscreen::ReplayMetrics;

use super::{
    BuildMetrics, MaterialId, OffscreenFrame, PassSelector, PropertyLayer, PropertyValue,
    RendererId, Rig, VIEW_TINT, cleared, image, layer, lists_frame, noop, records, upload_bytes,
};

/// What one build did to the lists, and the uploads it made.
struct Counted {
    replayed: u64,
    built: u64,
    replay: ReplayMetrics,
    uploads: Vec<Vec<u8>>,
}

fn counted(rig: &mut Rig, frame: &OffscreenFrame) -> Counted {
    let before = rig.runtime.stats();
    let metrics = BuildMetrics::default();
    let operations = rig
        .state
        .build_measured(&mut rig.runtime, &rig.arena, frame, Some(&metrics))
        .unwrap();
    let uploads = upload_bytes(&operations);
    drop(operations);
    let after = rig.runtime.stats();
    Counted {
        replayed: after.lists_replayed - before.lists_replayed,
        built: after.lists_built - before.lists_built,
        replay: metrics.replay.get(),
        uploads,
    }
}

/// The uploads a cold rig makes for `frame`, which has the materials and renderers of its own.
fn cold(frame: &OffscreenFrame) -> Vec<Vec<u8>> {
    let mut rig = noop();
    lists_frame(&mut rig);
    counted(&mut rig, frame).uploads
}

/// Warms a rig with the frame, changes it, and builds it again. The frame was built with every
/// list planned, and the second build is returned with the first one's uploads.
fn transition(
    (prepare, change): (
        impl FnOnce(&mut OffscreenFrame),
        impl FnOnce(&mut OffscreenFrame),
    ),
) -> (Counted, Vec<Vec<u8>>, OffscreenFrame) {
    let mut rig = noop();
    let mut frame = lists_frame(&mut rig);
    prepare(&mut frame);
    let first = counted(&mut rig, &frame);
    assert_eq!((first.replayed, first.built), (0, 3), "{:?}", first.replay);
    frame.records = records(&frame, 15.0, VIEW_TINT);
    change(&mut frame);
    (counted(&mut rig, &frame), first.uploads, frame)
}

/// The change keeps every list's operation and packs one list's constants again, and the bytes
/// are those of a cold build.
fn repacks(change: impl FnOnce(&mut OffscreenFrame)) {
    repacks_from(|_| {}, change);
}

fn repacks_from(
    prepare: impl FnOnce(&mut OffscreenFrame),
    change: impl FnOnce(&mut OffscreenFrame),
) {
    let (second, first, frame) = transition((prepare, change));
    assert_eq!(
        (second.replayed, second.built, second.replay.repacked),
        (3, 0, 1),
        "{:?}",
        second.replay
    );
    assert_eq!(second.replay.eligible, 3, "{:?}", second.replay);
    assert_eq!(
        second.replay.stamp_list
            + second.replay.stamp_draws
            + second.replay.stamp_globals
            + second.replay.effects,
        0,
        "{:?}",
        second.replay
    );
    assert_ne!(second.uploads, first);
    assert_eq!(second.uploads, cold(&frame));
}

/// The change plans exactly one list afresh, for the reason `reason` names.
fn misses(change: impl FnOnce(&mut OffscreenFrame), reason: impl Fn(&ReplayMetrics) -> usize) {
    let (second, _, frame) = transition((|_: &mut OffscreenFrame| {}, change));
    assert_eq!(
        (second.replayed, second.built),
        (2, 1),
        "{:?}",
        second.replay
    );
    assert_eq!(second.replay.repacked, 0, "{:?}", second.replay);
    assert_eq!(reason(&second.replay), 1, "{:?}", second.replay);
    assert_eq!(second.uploads, cold(&frame));
}

fn place(x: f32) -> PropertyValue {
    PropertyValue::Vector([x, 1.0, 0.0, 0.0])
}

#[test]
fn a_moved_renderer_keeps_its_list_and_packs_its_constants_again() {
    repacks(|frame| {
        let moved = frame.renderers.get_mut(&RendererId(3)).unwrap();
        std::sync::Arc::make_mut(&mut moved.per_draw)
            .values
            .set("_Place", place(0.5));
    });
}

#[test]
fn a_changed_per_draw_value_of_a_list_item_keeps_its_list() {
    let (second, first, frame) = {
        let mut rig = noop();
        let mut frame = lists_frame(&mut rig);
        let set = |frame: &mut OffscreenFrame, x: f32| {
            let mut records = records(frame, 15.0, VIEW_TINT);
            let super::Record::Draws(list) = &mut records[1] else {
                unreachable!()
            };
            let mut edited = (**list).clone();
            edited.draws[0].per_draw = layer(&[("_Place", [x, 1.0, 0.0, 0.0])]).into();
            *list = Arc::new(edited);
            frame.records = records;
        };
        set(&mut frame, 0.125);
        let first = counted(&mut rig, &frame);
        assert_eq!(first.built, 3);
        set(&mut frame, 0.625);
        (counted(&mut rig, &frame), first.uploads, frame)
    };
    assert_eq!(
        (second.replayed, second.built, second.replay.repacked),
        (3, 0, 1),
        "{:?}",
        second.replay
    );
    assert_ne!(second.uploads, first);
    assert_eq!(second.uploads, cold(&frame));
}

#[test]
fn a_changed_material_value_keeps_its_list() {
    repacks(|frame| {
        let material = frame.materials.get_mut(&MaterialId(3)).unwrap();
        let tint = PropertyValue::Vector([0.25, 0.25, 0.25, 1.0]);
        material.properties.values.set("_Tint", tint);
    });
}

#[test]
fn a_changed_property_block_value_keeps_its_list() {
    repacks_from(
        |frame| {
            let renderer = frame.renderers.get_mut(&RendererId(3)).unwrap();
            renderer.per_draw = PropertyLayer::default().into();
            std::sync::Arc::make_mut(&mut renderer.block)
                .values
                .set("_Place", place(0.125));
        },
        |frame| {
            let renderer = frame.renderers.get_mut(&RendererId(3)).unwrap();
            std::sync::Arc::make_mut(&mut renderer.block)
                .values
                .set("_Place", place(0.5));
        },
    );
}

#[test]
fn a_changed_slot_block_value_keeps_its_list() {
    let slot_place = |frame: &mut OffscreenFrame, x: f32| {
        let renderer = frame.renderers.get_mut(&RendererId(3)).unwrap();
        renderer.per_draw = PropertyLayer::default().into();
        std::sync::Arc::make_mut(&mut renderer.slot_blocks)
            .insert(0, layer(&[("_Place", [x, 1.0, 0.0, 0.0])]));
    };
    repacks_from(
        |frame| slot_place(frame, 0.125),
        |frame| slot_place(frame, 0.5),
    );
}

#[test]
fn a_changed_view_value_keeps_its_list() {
    repacks(|frame| frame.records = records(frame, 15.0, [0.1, 0.2, 0.3, 1.0]));
}

#[test]
fn repacked_lists_hold_the_new_values_so_the_next_build_replays_them_whole() {
    let mut rig = noop();
    let mut frame = lists_frame(&mut rig);
    counted(&mut rig, &frame);
    let tint = |frame: &mut OffscreenFrame, red: f32| {
        let material = frame.materials.get_mut(&MaterialId(3)).unwrap();
        material
            .properties
            .values
            .set("_Tint", PropertyValue::Vector([red, 0.25, 0.25, 1.0]));
        frame.records = records(frame, 15.0, VIEW_TINT);
    };
    tint(&mut frame, 0.25);
    assert_eq!(counted(&mut rig, &frame).replay.repacked, 1);
    let again = counted(&mut rig, &frame);
    assert_eq!((again.replayed, again.replay.repacked), (3, 0));
    // The value the list was planned with comes back: the stamp of the repacked list holds the
    // values it was repacked under, so this is one more value change, not a replay of the first.
    let original = PropertyValue::Vector([0.0, 0.0, 0.5, 1.0]);
    let reverted = frame.materials.get_mut(&MaterialId(3)).unwrap();
    reverted.properties.values.set("_Tint", original);
    frame.records = records(&frame, 15.0, VIEW_TINT);
    let back = counted(&mut rig, &frame);
    assert_eq!(back.replay.repacked, 1, "{:?}", back.replay);
    assert_eq!(back.uploads, cold(&frame));
}

#[test]
fn a_repacked_list_draws_what_a_cold_build_draws() {
    let mut rig = Rig::new();
    let mut frame = lists_frame(&mut rig);
    frame.records = cleared(records(&frame, 15.0, VIEW_TINT));
    image(&mut rig, &frame);
    let moved = frame.renderers.get_mut(&RendererId(3)).unwrap();
    std::sync::Arc::make_mut(&mut moved.per_draw)
        .values
        .set("_Place", place(0.5));
    let material = frame.materials.get_mut(&MaterialId(3)).unwrap();
    let tint = PropertyValue::Vector([0.25, 0.75, 0.25, 1.0]);
    material.properties.values.set("_Tint", tint);
    frame.records = cleared(records(&frame, 15.0, VIEW_TINT));
    let before = rig.runtime.stats();
    let drawn = image(&mut rig, &frame);
    let after = rig.runtime.stats();
    assert_eq!(
        (
            after.lists_replayed - before.lists_replayed,
            after.lists_built - before.lists_built
        ),
        (3, 0)
    );
    assert!(drawn[0].iter().any(|byte| *byte != 0), "something is drawn");
    let mut fresh = Rig::new();
    lists_frame(&mut fresh);
    assert_eq!(drawn, image(&mut fresh, &frame));
}

#[test]
fn a_texture_in_a_property_block_plans_the_list_afresh() {
    misses(
        |frame| {
            let renderer = frame.renderers.get_mut(&RendererId(3)).unwrap();
            std::sync::Arc::make_mut(&mut renderer.block)
                .textures
                .insert(
                    "_Albedo".to_owned(),
                    worldrunner_render_program::layers::TextureInput {
                        texture: super::super::ALBEDO,
                        sampler: None,
                    },
                );
        },
        |replay| replay.stamp_draws,
    );
}

#[test]
fn a_keyword_plans_the_list_afresh() {
    misses(
        |frame| {
            let material = frame.materials.get_mut(&MaterialId(3)).unwrap();
            material.keywords.push("K_BLUER".to_owned());
        },
        |replay| replay.stamp_draws,
    );
}

#[test]
fn a_renderer_that_names_another_mesh_plans_the_list_afresh() {
    misses(
        |frame| {
            frame.renderers.get_mut(&RendererId(3)).unwrap().mesh = super::SEPARATE_MESH;
        },
        |replay| replay.stamp_draws,
    );
}

#[test]
fn a_render_queue_change_plans_the_list_afresh() {
    misses(
        |frame| {
            frame
                .materials
                .get_mut(&MaterialId(3))
                .unwrap()
                .render_queue += 1;
        },
        |replay| replay.stamp_draws,
    );
}

#[test]
fn a_changed_pass_plans_the_list_afresh() {
    misses(
        |frame| {
            let super::Record::Draws(list) = &mut frame.records[4] else {
                unreachable!()
            };
            let mut edited = (**list).clone();
            edited.draws[0].pass = PassSelector::Index(1).into();
            *list = Arc::new(edited);
        },
        |replay| replay.stamp_list,
    );
}

#[test]
fn a_value_that_chooses_render_state_plans_the_list_afresh() {
    // The pass reads `_FrameColorMask` as its color mask, which picks its pipeline.
    let mut rig = noop();
    let mut frame = lists_frame(&mut rig);
    let masked = |frame: &mut OffscreenFrame, mask: f32| {
        let renderer = frame.renderers.get_mut(&RendererId(3)).unwrap();
        std::sync::Arc::make_mut(&mut renderer.block)
            .values
            .set("_FrameColorMask", PropertyValue::Float(mask));
        frame.records = records(frame, 15.0, VIEW_TINT);
    };
    masked(&mut frame, 15.0);
    counted(&mut rig, &frame);
    masked(&mut frame, 0.0);
    let second = counted(&mut rig, &frame);
    assert_eq!(second.replay.repacked, 0, "{:?}", second.replay);
    assert_eq!(second.replay.stamp_draws, 1, "{:?}", second.replay);
    assert_eq!(second.built, 1);
    assert_eq!(second.uploads, cold(&frame));
}

#[test]
fn a_value_that_appears_plans_the_list_afresh() {
    misses(
        |frame| {
            let renderer = frame.renderers.get_mut(&RendererId(3)).unwrap();
            std::sync::Arc::make_mut(&mut renderer.block)
                .values
                .set("_Tint", place(0.5));
        },
        |replay| replay.stamp_draws,
    );
}
