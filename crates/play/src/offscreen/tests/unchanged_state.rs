//! Commands that leave the running state as it was build no new state. A global written with the
//! value it already holds adds no globals record and copies nothing, and the draws under one view
//! setup share one view layer, which a setup, a new target size or a different destination
//! replaces.
//!
//! What a draw sees is read back from the frame the way the build reads it: the last globals
//! record before the draw, or the frame's own globals when none came yet.

use std::sync::Arc;

use glam::Mat4;
use worldrunner_render_program::layers::PropertyLayer;
use worldrunner_render_program::properties::PropertyValue as ProgramValue;
use worldrunner_render_program::unity::offscreen::frame::{GlobalState, Record};
use worldrunner_world_simulation::graphics::{OffscreenWork, PropertyValue, TargetRef, TextureRef};
use worldrunner_world_simulation::presentation::Camera;
use worldrunner_world_simulation::{ComponentDesc, World};

use super::super::builtins::SCREEN_PARAMS;
use super::super::frame::{Adapted, Skip};
use super::support::{object, render_texture, set_global_in_earlier_take, texture_slot};
use super::viewport::{Rig, rig};

const X: &str = "_X";

fn set_x(rig: &mut Rig, value: f32) {
    rig.record(OffscreenWork::SetGlobal(PropertyValue::Float(
        X.into(),
        value,
    )));
}

fn keyword(rig: &mut Rig, name: &str, enabled: bool) {
    rig.record(OffscreenWork::SetGlobalKeyword {
        name: name.into(),
        enabled,
    });
}

/// The global state each drawing record of the frame reads, in order.
fn seen_by_draws(adapted: &Adapted) -> Vec<Arc<GlobalState>> {
    let mut current = Arc::clone(&adapted.frame.globals);
    let mut seen = Vec::new();
    for record in &adapted.frame.records {
        match record {
            Record::Globals(state) => current = Arc::clone(state),
            Record::Draws(_) | Record::Procedural(_) => seen.push(Arc::clone(&current)),
            _ => {}
        }
    }
    seen
}

fn x_of(state: &GlobalState) -> Option<f32> {
    match state.values.values.get(X) {
        Some(ProgramValue::Float(value)) => Some(*value),
        _ => None,
    }
}

fn globals_records(adapted: &Adapted) -> usize {
    adapted
        .frame
        .records
        .iter()
        .filter(|record| matches!(record, Record::Globals(_)))
        .count()
}

fn draw_positions(adapted: &Adapted) -> Vec<usize> {
    adapted
        .frame
        .records
        .iter()
        .enumerate()
        .filter(|(_, record)| matches!(record, Record::Draws(_) | Record::Procedural(_)))
        .map(|(index, _)| index)
        .collect()
}

fn draw_lists(adapted: &Adapted) -> Vec<Arc<PropertyLayer>> {
    adapted
        .frame
        .records
        .iter()
        .filter_map(|record| match record {
            Record::Draws(list) => Some(Arc::clone(&list.values)),
            Record::Procedural(draw) => Some(Arc::clone(&draw.values)),
            _ => None,
        })
        .collect()
}

#[test]
fn n_draws_with_an_unchanged_global_between_them_make_one_globals_record() {
    let mut rig = rig();
    rig.bind();
    for _ in 0..200 {
        set_x(&mut rig, 1.0);
        rig.draw_mesh();
    }
    let adapted = rig.run();
    assert_eq!(adapted.frame.records.len(), 201);
    assert_eq!(globals_records(&adapted), 1);
    assert_eq!(adapted.report.globals_records, 1);
    // The frame still holds the state it started from, so the one change copies it once.
    assert_eq!(adapted.report.globals_clones, 1);
    let seen = seen_by_draws(&adapted);
    assert_eq!(seen.len(), 200);
    assert!(seen.iter().all(|state| x_of(state) == Some(1.0)));
}

#[test]
fn a_global_written_with_the_value_the_world_started_with_makes_no_record_and_no_copy() {
    let mut rig = rig();
    set_global_in_earlier_take(&mut rig.world, PropertyValue::Float(X.into(), 1.0));
    rig.bind();
    for _ in 0..200 {
        set_x(&mut rig, 1.0);
        rig.draw_mesh();
    }
    let adapted = rig.run();
    assert_eq!(globals_records(&adapted), 0);
    assert_eq!(adapted.report.globals_records, 0);
    assert_eq!(adapted.report.globals_clones, 0);
    let seen = seen_by_draws(&adapted);
    assert_eq!(seen.len(), 200);
    assert!(seen.iter().all(|state| x_of(state) == Some(1.0)));
}

#[test]
fn ordered_writes_preserve_signed_zero_and_skip_only_identical_bits() {
    let mut rig = rig();
    set_global_in_earlier_take(&mut rig.world, PropertyValue::Float(X.into(), 0.0));
    rig.bind();
    let sequence = [0.0, -0.0, -0.0, 0.0];
    for value in sequence {
        set_x(&mut rig, value);
        rig.draw_mesh();
    }
    let adapted = rig.run();
    let seen = seen_by_draws(&adapted);
    let bits: Vec<_> = seen
        .iter()
        .map(|state| x_of(state).unwrap().to_bits())
        .collect();
    assert_eq!(bits, sequence.map(f32::to_bits));
    assert_eq!(globals_records(&adapted), 2);
    assert_eq!(adapted.report.globals_clones, 2);
    assert!(Arc::ptr_eq(&seen[0], &adapted.frame.globals));
    assert!(Arc::ptr_eq(&seen[1], &seen[2]));
}

#[test]
fn a_changed_global_still_orders_before_the_draw_that_sees_it() {
    let sequence = [1.0, 1.0, 2.0, 2.0, 1.0, 3.0, 3.0, 1.0];
    let mut rig = rig();
    rig.bind();
    for value in sequence {
        set_x(&mut rig, value);
        rig.draw_mesh();
    }
    let adapted = rig.run();
    let seen: Vec<_> = seen_by_draws(&adapted)
        .iter()
        .map(|state| x_of(state))
        .collect();
    assert_eq!(seen, sequence.map(Some));
    assert_eq!(globals_records(&adapted), 5, "1, 2, 1, 3 and 1 again");
    // Every record that carries a change comes directly before the draw that first reads it.
    let kinds: Vec<_> = adapted
        .frame
        .records
        .iter()
        .map(|record| matches!(record, Record::Globals(_)))
        .collect();
    assert_eq!(
        kinds,
        [
            true, false, false, true, false, false, true, false, true, false, false, true, false
        ]
    );
}

#[test]
fn a_global_that_alternates_makes_a_record_for_each_change() {
    let mut rig = rig();
    rig.bind();
    for index in 0..200 {
        set_x(&mut rig, if index % 2 == 0 { 1.0 } else { 2.0 });
        rig.draw_mesh();
    }
    let adapted = rig.run();
    assert_eq!(globals_records(&adapted), 200);
    let seen = seen_by_draws(&adapted);
    for (index, state) in seen.iter().enumerate() {
        let expected = if index % 2 == 0 { 1.0 } else { 2.0 };
        assert_eq!(x_of(state), Some(expected), "draw {index}");
    }
}

#[test]
fn every_kind_of_global_set_to_its_current_value_is_a_no_op() {
    let identity = Mat4::IDENTITY.to_cols_array();
    let values = [
        PropertyValue::Float("_F".into(), 0.5),
        PropertyValue::Int("_I".into(), 7),
        PropertyValue::Vector("_V".into(), [1.0, 2.0, 3.0, 4.0]),
        PropertyValue::Matrix("_M".into(), identity),
        PropertyValue::VectorArray("_VA".into(), vec![[1.0; 4], [2.0; 4]]),
        PropertyValue::MatrixArray("_MA".into(), vec![identity; 2]),
    ];
    for value in values {
        let mut rig = rig();
        rig.bind();
        for _ in 0..3 {
            rig.record(OffscreenWork::SetGlobal(value.clone()));
            rig.draw_mesh();
        }
        let adapted = rig.run();
        assert_eq!(globals_records(&adapted), 1, "{value:?}");
        assert_eq!(adapted.report.globals_clones, 1, "{value:?}");
    }
}

#[test]
fn a_keyword_set_to_its_current_state_is_a_no_op() {
    let mut rig = rig();
    rig.bind();
    keyword(&mut rig, "FOG", true);
    rig.draw_mesh();
    keyword(&mut rig, "FOG", true);
    rig.draw_mesh();
    keyword(&mut rig, "FOG", false);
    rig.draw_mesh();
    keyword(&mut rig, "FOG", false);
    rig.draw_mesh();
    keyword(&mut rig, "NEVER_SET", false);
    rig.draw_mesh();
    let adapted = rig.run();
    assert_eq!(globals_records(&adapted), 2);
    assert_eq!(adapted.report.globals_clones, 2);
    let seen: Vec<_> = seen_by_draws(&adapted)
        .iter()
        .map(|state| state.keywords.clone())
        .collect();
    let fog = vec!["FOG".to_owned()];
    assert_eq!(seen, [fog.clone(), fog, vec![], vec![], vec![]]);
}

#[test]
fn cancelled_keywords_leave_later_draw_lists_at_the_same_positions() {
    let mut rig = rig();
    rig.bind();
    keyword(&mut rig, "FOG", true);
    rig.draw_mesh();
    for _ in 0..3 {
        keyword(&mut rig, "WATER", true);
        keyword(&mut rig, "FOG", false);
        keyword(&mut rig, "WATER", false);
        keyword(&mut rig, "FOG", true);
        rig.draw_mesh();
    }
    keyword(&mut rig, "FOG", false);
    rig.draw_mesh();
    keyword(&mut rig, "FOG", true);
    rig.draw_mesh();

    let adapted = rig.run();
    let seen = seen_by_draws(&adapted);
    assert!(seen[..4].iter().all(|state| state.keywords == ["FOG"]));
    assert!(seen[4].keywords.is_empty());
    assert_eq!(seen[5].keywords, ["FOG"]);
    assert_eq!(draw_positions(&adapted), [1, 2, 3, 4, 6, 8]);
    assert_eq!(globals_records(&adapted), 3);
    assert_eq!(adapted.report.globals_records, 3);
}

#[test]
fn mixed_cancellations_keep_real_value_and_keyword_changes_ordered() {
    let mut rig = rig();
    set_global_in_earlier_take(&mut rig.world, PropertyValue::Float(X.into(), 0.0));
    rig.bind();
    rig.draw_mesh();
    set_x(&mut rig, -0.0);
    keyword(&mut rig, "FOG", true);
    set_x(&mut rig, 0.0);
    keyword(&mut rig, "FOG", false);
    rig.draw_procedural();
    set_x(&mut rig, 2.0);
    set_x(&mut rig, -0.0);
    rig.draw_mesh();
    set_x(&mut rig, 0.0);
    keyword(&mut rig, "FOG", true);
    set_x(&mut rig, -0.0);
    rig.draw_procedural();
    set_x(&mut rig, 0.0);
    rig.draw_mesh();

    let adapted = rig.run();
    let seen = seen_by_draws(&adapted);
    let bits: Vec<_> = seen
        .iter()
        .map(|state| x_of(state).unwrap().to_bits())
        .collect();
    assert_eq!(bits, [0.0, 0.0, -0.0, -0.0, 0.0].map(f32::to_bits));
    assert!(seen[..3].iter().all(|state| state.keywords.is_empty()));
    assert!(seen[3..].iter().all(|state| state.keywords == ["FOG"]));
    assert_eq!(draw_positions(&adapted), [0, 1, 3, 5, 7]);
    assert_eq!(globals_records(&adapted), 3);
}

#[test]
fn texture_cancellations_preserve_an_explicit_none_marker() {
    let mut rig = rig();
    let target = rig.target;
    rig.bind();
    let set = |rig: &mut Rig, texture| {
        rig.record(OffscreenWork::SetGlobal(PropertyValue::Texture(
            "_T".into(),
            texture_slot(texture),
        )));
    };
    rig.draw_mesh();
    for _ in 0..2 {
        set(&mut rig, TextureRef::Render(target));
        set(&mut rig, TextureRef::None);
        rig.draw_mesh();
    }
    let adapted = rig.run();
    let seen = seen_by_draws(&adapted);
    assert!(
        seen.iter()
            .all(|state| !state.values.textures.contains_key("_T"))
    );
    assert!(!seen[0].values.none_textures.contains("_T"));
    assert!(
        seen[1..]
            .iter()
            .all(|state| state.values.none_textures.contains("_T"))
    );
    assert_eq!(draw_positions(&adapted), [0, 2, 3]);
    assert_eq!(globals_records(&adapted), 1);
}

#[test]
fn a_texture_global_set_to_its_current_state_is_a_no_op() {
    let mut rig = rig();
    let held = rig.target;
    rig.bind();
    let set = |rig: &mut Rig, texture| {
        rig.record(OffscreenWork::SetGlobal(PropertyValue::Texture(
            "_T".into(),
            texture_slot(texture),
        )));
    };
    for texture in [
        TextureRef::Render(held),
        TextureRef::Render(held),
        TextureRef::None,
        TextureRef::None,
        TextureRef::Render(held),
    ] {
        set(&mut rig, texture);
        rig.draw_mesh();
    }
    let adapted = rig.run();
    assert_eq!(globals_records(&adapted), 3, "set, cleared, set again");
    let seen = seen_by_draws(&adapted);
    let holds: Vec<_> = seen
        .iter()
        .map(|state| state.values.textures.contains_key("_T"))
        .collect();
    assert_eq!(holds, [true, true, false, false, true]);
    let none: Vec<_> = seen
        .iter()
        .map(|state| state.values.none_textures.contains("_T"))
        .collect();
    assert_eq!(none, [false, false, true, true, false]);
}

fn set_view(rig: &mut Rig, scale: f32) {
    rig.record(OffscreenWork::SetViewProjection {
        view: Mat4::from_scale(glam::Vec3::splat(scale)).to_cols_array(),
        projection: Mat4::IDENTITY.to_cols_array(),
    });
}

fn all_share(layers: &[Arc<PropertyLayer>]) -> bool {
    layers
        .windows(2)
        .all(|pair| Arc::ptr_eq(&pair[0], &pair[1]))
}

#[test]
fn draws_under_one_view_setup_share_one_view_layer() {
    let mut rig = rig();
    rig.bind();
    set_view(&mut rig, 1.0);
    for _ in 0..200 {
        rig.draw_mesh();
    }
    let adapted = rig.run();
    let layers = draw_lists(&adapted);
    assert_eq!(layers.len(), 200);
    assert!(all_share(&layers));
    assert_eq!(adapted.report.view_layers_built, 1);
}

#[test]
fn a_mesh_draw_and_a_procedural_draw_under_one_view_setup_share_it() {
    let mut rig = rig();
    rig.bind();
    set_view(&mut rig, 1.0);
    rig.draw_mesh();
    rig.draw_procedural();
    rig.draw_mesh();
    rig.draw_list();
    let adapted = rig.run();
    let layers = draw_lists(&adapted);
    assert_eq!(layers.len(), 3);
    assert!(all_share(&layers));
    assert_eq!(adapted.report.view_layers_built, 1);
}

#[test]
fn a_second_view_setup_makes_a_second_layer_and_only_the_later_draws_see_it() {
    let mut rig = rig();
    rig.bind();
    set_view(&mut rig, 1.0);
    for _ in 0..100 {
        rig.draw_mesh();
    }
    set_view(&mut rig, 2.0);
    for _ in 0..100 {
        rig.draw_mesh();
    }
    let adapted = rig.run();
    let layers = draw_lists(&adapted);
    assert_eq!(layers.len(), 200);
    assert!(all_share(&layers[..100]));
    assert!(all_share(&layers[100..]));
    assert!(!Arc::ptr_eq(&layers[0], &layers[100]));
    assert_ne!(*layers[0], *layers[100]);
    assert_eq!(adapted.report.view_layers_built, 2);
}

#[test]
fn a_target_of_another_size_rebuilds_the_view_layer() {
    let mut rig = rig();
    let small = render_texture(&mut rig.world, [4, 4]);
    rig.bind();
    set_view(&mut rig, 1.0);
    rig.draw_mesh();
    rig.draw_mesh();
    rig.record(OffscreenWork::SetRenderTarget {
        color: vec![TargetRef::Render(small)],
        depth: None,
        mip: 0,
        face: -1,
        slice: -1,
    });
    rig.draw_mesh();
    rig.draw_mesh();
    let adapted = rig.run();
    let layers = draw_lists(&adapted);
    assert_eq!(layers.len(), 4);
    assert!(Arc::ptr_eq(&layers[0], &layers[1]));
    assert!(Arc::ptr_eq(&layers[2], &layers[3]));
    assert!(!Arc::ptr_eq(&layers[1], &layers[2]));
    let width = |layer: &PropertyLayer| match layer.values.get(SCREEN_PARAMS) {
        Some(ProgramValue::Vector(value)) => value[0],
        other => panic!("{other:?}"),
    };
    assert_eq!((width(&layers[0]), width(&layers[2])), (8.0, 4.0));
    assert_eq!(adapted.report.view_layers_built, 2);
}

#[test]
fn a_camera_setup_for_another_destination_rebuilds_the_view_layer() {
    let mut rig = rig();
    let destination = render_texture(&mut rig.world, [8, 8]);
    rig.bind();
    for target in [
        TargetRef::Render(destination),
        TargetRef::Render(destination),
        TargetRef::CameraTarget,
    ] {
        rig.record(OffscreenWork::SetupCamera {
            camera: rig.camera,
            view: Mat4::IDENTITY.to_cols_array(),
            projection: Mat4::IDENTITY.to_cols_array(),
            target,
            buffers: None,
            bind_targets: false,
        });
        rig.draw_procedural();
    }
    let adapted = rig.run();
    let layers = draw_lists(&adapted);
    assert_eq!(layers.len(), 3);
    assert_ne!(*layers[0], *layers[2], "texture and screen projections");
    assert_eq!(*layers[0], *layers[1]);
    assert_eq!(adapted.report.view_layers_built, 2);
}

fn partial_camera(world: &mut World) -> worldrunner_world_simulation::ComponentHandle {
    let holder = object(world, 0, glam::Vec3::ZERO, glam::Quat::IDENTITY);
    let half = Camera {
        viewport: [0.0, 0.0, 0.5, 1.0],
        ..Camera::default()
    };
    world
        .add_component(holder, ComponentDesc::Camera(half))
        .unwrap()
}

#[test]
fn a_camera_that_draws_to_part_of_its_target_still_leaves_its_draws_out() {
    let mut rig = rig();
    let partial = partial_camera(&mut rig.world);
    rig.bind();
    set_view(&mut rig, 1.0);
    rig.draw_mesh();
    rig.draw_mesh();
    rig.record(OffscreenWork::SetupCamera {
        camera: partial,
        view: Mat4::IDENTITY.to_cols_array(),
        projection: Mat4::IDENTITY.to_cols_array(),
        target: TargetRef::Render(rig.target),
        buffers: None,
        bind_targets: true,
    });
    rig.draw_mesh();
    rig.draw_procedural();
    rig.draw_mesh();
    // A new view and projection keep the camera's rectangle.
    set_view(&mut rig, 2.0);
    rig.draw_mesh();
    let adapted = rig.run();
    assert_eq!(adapted.report.skipped.get(&Skip::PartialViewport), Some(&4));
    let layers = draw_lists(&adapted);
    assert_eq!(layers.len(), 2, "the two before the partial setup");
    assert!(all_share(&layers));
    assert_eq!(adapted.report.view_layers_built, 1);
}
