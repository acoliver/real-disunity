use super::disunity_presentation_screen;
use crate::graphics_snapshot::{disunity_profile_graphics_update, stop_profile};
use crate::presentation::{DisunityPresentation, disunity_presentation_prepare};
use crate::profile::{clear_profile_records, drain_profile_records};
use std::{collections::BTreeMap, sync::Arc};
use worldrunner_world_simulation::{
    ComponentDesc, ObjectDesc, ParentSpace,
    presentation::Camera,
    ui::{Canvas, CanvasMode, CanvasRenderer, RectTransform, UiExtraUv, UiGeometry, UiVertex},
};

/// A world with a camera and an overlay canvas of one renderer, already prepared at 80 by 40.
fn prepared_canvas_world() -> u64 {
    let mut store = crate::store::lock_store();
    let world = crate::store::create_world(&mut store).unwrap();
    let session = store.session_mut(world).unwrap();
    let camera = session.native.create_object(ObjectDesc::default()).unwrap();
    session
        .native
        .add_component(camera, ComponentDesc::Camera(Camera::default()))
        .unwrap();
    // An overlay canvas with one renderer, so the UI plan carries the
    // viewport it was prepared at and the stored plan's camera is compared
    // against it when the UI is composed over the plan.
    let root = session.native.create_object(ObjectDesc::default()).unwrap();
    session
        .native
        .add_component(root, ComponentDesc::RectTransform(RectTransform::default()))
        .unwrap();
    session
        .native
        .add_component(
            root,
            ComponentDesc::Canvas(Canvas {
                mode: CanvasMode::ScreenSpaceOverlay,
                ..Default::default()
            }),
        )
        .unwrap();
    let leaf = session.native.create_object(ObjectDesc::default()).unwrap();
    session
        .native
        .set_parent(leaf, Some(root), ParentSpace::KeepLocal)
        .unwrap();
    session
        .native
        .add_component(leaf, ComponentDesc::RectTransform(RectTransform::default()))
        .unwrap();
    let vertices = [
        (-8., -8., 0., 0.),
        (-8., 8., 0., 1.),
        (8., 8., 1., 1.),
        (8., -8., 1., 0.),
    ]
    .map(|(x, y, u, v)| UiVertex {
        position: [x, y, 0.],
        uv: [u, v],
        color: [1.; 4],
        normal: [0.; 3],
        extra_uv: UiExtraUv::default(),
    });
    let geometry = Arc::new(UiGeometry::new(vertices.into(), vec![0, 1, 2, 2, 3, 0]).unwrap());
    session
        .native
        .add_component(
            leaf,
            ComponentDesc::CanvasRenderer(CanvasRenderer {
                geometry: Some(geometry),
                ..Default::default()
            }),
        )
        .unwrap();
    drop(store);

    let mut header = DisunityPresentation::default();
    assert_eq!(
        unsafe { disunity_presentation_prepare(world, 80, 40, 18, &mut header) }.code,
        0
    );
    assert_eq!(header.present, 1);
    world
}

#[test]
fn screen_refresh_at_a_new_size_composes_over_the_stored_plan() {
    let world = prepared_canvas_world();

    // A resize between the full extraction and the screen-only refresh: the
    // stored world plan still carries the old viewport, but the refresh must
    // compose this frame's UI at the new size rather than refuse.
    let mut refreshed = DisunityPresentation::default();
    let result = unsafe { disunity_presentation_screen(world, 160, 40, 18, &mut refreshed) };
    assert_eq!(result.code, 0, "screen refresh at the resized viewport");
    assert_eq!(refreshed.present, 1);
    assert_eq!((refreshed.width, refreshed.height), (160, 40));

    crate::store::destroy_world(&mut crate::store::lock_store(), world).unwrap();
}

/// The UI records one screen refresh at `width` by 40 leaves, by stage. `profiled` turns the
/// graphics timing on for the refresh alone.
fn ui_records(world: u64, width: u32, profiled: bool) -> BTreeMap<String, u128> {
    clear_profile_records();
    if profiled {
        assert_eq!(disunity_profile_graphics_update(world, 3).code, 0);
    }
    let mut header = DisunityPresentation::default();
    let result = unsafe { disunity_presentation_screen(world, width, 40, 18, &mut header) };
    stop_profile();
    assert_eq!(result.code, 0);
    drain_profile_records(world)
        .iter()
        .filter_map(|line| {
            let (stage, value) = line.split_once(" stage=")?.1.split_once(" ns=")?;
            stage
                .starts_with("screen_ui_")
                .then(|| (stage.to_owned(), value.parse().unwrap()))
        })
        .collect()
}

fn assert_recorded(records: &BTreeMap<String, u128>, stages: &[&str]) {
    for stage in stages {
        assert!(
            records[&format!("screen_ui_{stage}")] > 0,
            "{stage}: {records:?}"
        );
    }
}

fn assert_zero(records: &BTreeMap<String, u128>, stages: &[&str]) {
    for stage in stages {
        assert_eq!(records[&format!("screen_ui_{stage}")], 0, "{stage}");
    }
}

fn assert_exact_profile_stages(records: &BTreeMap<String, u128>) {
    let stages: Vec<_> = records.keys().map(String::as_str).collect();
    assert_eq!(
        stages,
        [
            "screen_ui_add_dependencies",
            "screen_ui_ancestry",
            "screen_ui_assemble",
            "screen_ui_cause_activity",
            "screen_ui_cause_discovery",
            "screen_ui_cause_enabled",
            "screen_ui_cause_frame_inputs",
            "screen_ui_cause_hierarchy",
            "screen_ui_cause_rect",
            "screen_ui_cause_render",
            "screen_ui_cause_transform",
            "screen_ui_changed_rectangles",
            "screen_ui_counting",
            "screen_ui_drop_previous_layout",
            "screen_ui_fallbacks",
            "screen_ui_hidden_rectangles",
            "screen_ui_layout",
            "screen_ui_layout_dependencies",
            "screen_ui_layout_inputs",
            "screen_ui_layout_rectangles",
            "screen_ui_layout_resolve",
            "screen_ui_layout_sort",
            "screen_ui_leaf_patches",
            "screen_ui_nodes",
            "screen_ui_owned_components",
            "screen_ui_rectangles",
            "screen_ui_refresh",
            "screen_ui_refresh_clips",
            "screen_ui_remove_dependencies",
            "screen_ui_rows",
            "screen_ui_sync",
            "screen_ui_uses_mask",
            "screen_ui_whole_refreshes",
        ]
    );
}

#[test]
fn a_profiled_screen_refresh_splits_the_ui_time_and_counts_its_work() {
    let world = prepared_canvas_world();

    let resized = ui_records(world, 160, true);
    assert_exact_profile_stages(&resized);
    assert_eq!(resized["screen_ui_whole_refreshes"], 1);
    assert_eq!(resized["screen_ui_cause_frame_inputs"], 1);
    assert_recorded(&resized, &["nodes", "rectangles", "changed_rectangles"]);
    assert_zero(&resized, &["leaf_patches", "hidden_rectangles"]);
    assert!(
        resized["screen_ui_layout_inputs"]
            + resized["screen_ui_layout_rectangles"]
            + resized["screen_ui_layout_resolve"]
            + resized["screen_ui_layout_sort"]
            <= resized["screen_ui_layout"],
        "{resized:?}"
    );
    assert!(
        resized["screen_ui_layout"]
            + resized["screen_ui_layout_dependencies"]
            + resized["screen_ui_remove_dependencies"]
            + resized["screen_ui_add_dependencies"]
            + resized["screen_ui_owned_components"]
            + resized["screen_ui_ancestry"]
            + resized["screen_ui_refresh_clips"]
            + resized["screen_ui_uses_mask"]
            + resized["screen_ui_drop_previous_layout"]
            + resized["screen_ui_rows"]
            <= resized["screen_ui_refresh"],
        "{resized:?}"
    );

    // Nothing changed since, so the kept UI is returned without refreshing or assembling.
    let unchanged = ui_records(world, 160, true);
    assert_exact_profile_stages(&unchanged);
    assert_zero(
        &unchanged,
        &[
            "whole_refreshes",
            "refresh",
            "layout",
            "rows",
            "layout_inputs",
            "layout_resolve",
            "layout_rectangles",
            "layout_sort",
            "layout_dependencies",
            "remove_dependencies",
            "add_dependencies",
            "owned_components",
            "ancestry",
            "refresh_clips",
            "uses_mask",
            "drop_previous_layout",
            "counting",
            "nodes",
            "rectangles",
            "hidden_rectangles",
            "changed_rectangles",
            "assemble",
            "cause_activity",
            "cause_discovery",
            "cause_enabled",
            "cause_frame_inputs",
            "cause_hierarchy",
            "cause_rect",
            "cause_render",
            "cause_transform",
        ],
    );

    crate::store::destroy_world(&mut crate::store::lock_store(), world).unwrap();
}

#[test]
fn an_unprofiled_screen_refresh_records_no_ui_times() {
    let world = prepared_canvas_world();
    assert!(ui_records(world, 160, false).is_empty());
    crate::store::destroy_world(&mut crate::store::lock_store(), world).unwrap();
}
