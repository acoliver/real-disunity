//! Partial draw lists preserve the ordered work and the skip diagnostics of a cold build.

use std::sync::Arc;

use worldrunner_render_program::ids::{MaterialId, RendererId, ShaderId, TextureId};
use worldrunner_render_program::layers::{PropertyLayer, TextureInput};
use worldrunner_render_program::unity::offscreen::frame::{Clear, OffscreenFrame, Record};
use worldrunner_render_program::unity::offscreen::{
    ConstantsUse, FeedbackLoopDraws, ListDraws, MissingBufferDraws, MissingChannelDraws,
    MissingTextureDraws, OffscreenError, UnmatchedPasses,
};
use worldrunner_render_program::unity::shader::{PassSelector, ProgramShader};
use worldrunner_render_program::unity::synthetic::VERTEX;
use worldrunner_render_program::unity::synthetic::shaders::{
    POSITION, POSITION_AND_UV, TINT, camera_pass_reading, camera_passes,
};

use super::super::super::buffers::{COLORS, PROPERTIES, reading};
use super::super::super::camera::{LEFT, TARGET, alpha, halves};
use super::super::super::lists::whole;
use super::super::super::rig::{NEAR_QUAD, quad, source};
use super::super::cold_equivalence_cases::{Operation, signature_of};
use super::{Rig, build_inspecting, item, list, noop};

const SKIPPED_SHADER: ShaderId = ShaderId(2);
const ALBEDO: TextureId = TextureId(15);
const SKIPPED_MATERIAL: MaterialId = MaterialId(2);

#[derive(Debug, PartialEq, Eq)]
struct Build {
    operations: Vec<Operation>,
    lists: Vec<ListDraws>,
    draws: usize,
    constants: ConstantsUse,
    missing: Vec<String>,
    texture_lookups: Vec<String>,
    unmatched: Vec<UnmatchedPasses>,
    textures: Vec<MissingTextureDraws>,
    channels: Vec<MissingChannelDraws>,
    buffers: Vec<MissingBufferDraws>,
    feedback: Vec<FeedbackLoopDraws>,
}

fn check(
    rig: &mut Rig,
    frame: &OffscreenFrame,
    (built, replayed): (u64, u64),
    draws: usize,
) -> Build {
    let mut seen = None;
    let outcome = build_inspecting(rig, frame, |operations| {
        seen = Some(Build {
            operations: signature_of(operations),
            lists: operations.list_draws(),
            draws: operations.planned_draws(),
            constants: operations.constants_use(),
            missing: operations.missing().to_vec(),
            texture_lookups: operations.looked_up_textures().iter().cloned().collect(),
            unmatched: operations.unmatched_passes(),
            textures: operations.missing_texture_draws(),
            channels: operations.missing_channel_draws(),
            buffers: operations.missing_buffer_draws(),
            feedback: operations.feedback_loop_draws(),
        });
    });
    assert_eq!(
        (outcome.built, outcome.replayed),
        (built, replayed),
        "{outcome:?}"
    );
    assert_eq!(outcome.draws, if replayed == 0 { 0 } else { draws as u64 });
    assert_eq!(outcome.planned_draws, if built == 0 { 0 } else { draws });
    let seen = seen.unwrap();
    assert_eq!(seen.draws, draws);
    assert_eq!(seen.lists.len(), 1);
    assert_eq!(seen.lists[0].drawn, draws);
    seen
}

fn fixture(rig: &mut Rig, pass: PassSelector) -> OffscreenFrame {
    let mut frame = halves(rig, 1 << LEFT);
    frame.records = vec![Record::Clear {
        target: whole(TARGET),
        clear: Clear {
            color: Some([0.0; 4]),
            depth: None,
            stencil: None,
        },
    }];
    // Stabilize offscreen texture residency across the first and second list builds.
    rig.build(&frame).unwrap();
    frame.records.push(list(
        TARGET,
        &Arc::new(PropertyLayer::default()),
        vec![item(2, pass), item(1, alpha())],
    ));
    frame
}

fn skipped_properties(frame: &mut OffscreenFrame) -> &mut PropertyLayer {
    &mut frame
        .materials
        .get_mut(&SKIPPED_MATERIAL)
        .unwrap()
        .properties
}

fn use_albedo(frame: &mut OffscreenFrame, texture: TextureId) {
    skipped_properties(frame).textures.insert(
        "_Albedo".to_owned(),
        TextureInput {
            texture,
            sampler: None,
        },
    );
}

fn upload_albedo(rig: &mut Rig) {
    rig.state
        .set_texture(&mut rig.runtime, &source(ALBEDO.0, [1, 1], vec![255; 4]))
        .unwrap();
}

fn textured(rig: &mut Rig) -> OffscreenFrame {
    fixture(rig, PassSelector::Index(1))
}

fn unmatched(rig: &mut Rig) -> OffscreenFrame {
    let mut frame = textured(rig);
    frame.materials.get_mut(&SKIPPED_MATERIAL).unwrap().shader = Some(SKIPPED_SHADER);
    let single = camera_pass_reading(TINT, &POSITION_AND_UV);
    rig.state.add_shader(
        SKIPPED_SHADER,
        ProgramShader::new(single.shader, single.chunks).unwrap(),
    );
    upload_albedo(rig);
    use_albedo(&mut frame, ALBEDO);
    frame
}

fn register_matching_shader(rig: &mut Rig) {
    let both = camera_passes();
    rig.state.add_shader(
        SKIPPED_SHADER,
        ProgramShader::new(both.shader, both.chunks).unwrap(),
    );
}

#[test]
fn a_registration_used_only_by_a_skipped_draw_invalidates_the_list() {
    let mut rig = noop();
    let frame = unmatched(&mut rig);
    let initial = check(&mut rig, &frame, (1, 0), 1);
    assert_eq!(initial.lists[0].unmatched, 1);
    assert_eq!(
        initial.unmatched,
        [UnmatchedPasses {
            key: "index".to_owned(),
            selected: vec!["1".to_owned()],
            tags: vec![],
            passes: 1,
            draws: 1
        }]
    );
    assert_eq!(check(&mut rig, &frame, (0, 1), 1), initial);
    assert_eq!(check(&mut rig, &frame, (0, 1), 1), initial);

    // The same frame and draw-list Arc now select a pass on the skipped draw's shader.
    register_matching_shader(&mut rig);
    let rebuilt = check(&mut rig, &frame, (1, 0), 2);
    assert!(rebuilt.unmatched.is_empty());
    let mut cold = noop();
    let cold_frame = unmatched(&mut cold);
    register_matching_shader(&mut cold);
    assert_eq!(rebuilt, check(&mut cold, &cold_frame, (1, 0), 2));
    assert_eq!(check(&mut rig, &frame, (0, 1), 2), rebuilt);
}

#[test]
fn shifted_partial_list_replays_until_its_skipped_shader_is_replaced() {
    let mut rig = noop();
    let mut frame = unmatched(&mut rig);
    let initial = check(&mut rig, &frame, (1, 0), 1);
    assert_eq!(initial.lists[0].unmatched, 1);
    frame
        .records
        .insert(1, Record::Globals(Arc::clone(&frame.globals)));
    let mut cold = noop();
    let mut fresh = unmatched(&mut cold);
    fresh
        .records
        .insert(1, Record::Globals(Arc::clone(&fresh.globals)));
    let shifted = check(&mut cold, &fresh, (1, 0), 1);
    assert_eq!(shifted.unmatched, initial.unmatched);
    assert_eq!(check(&mut rig, &frame, (0, 1), 1), shifted);

    register_matching_shader(&mut rig);
    let rebuilt = check(&mut rig, &frame, (1, 0), 2);
    assert!(rebuilt.unmatched.is_empty());
    let mut cold = noop();
    let mut fresh = unmatched(&mut cold);
    fresh
        .records
        .insert(1, Record::Globals(Arc::clone(&fresh.globals)));
    register_matching_shader(&mut cold);
    assert_eq!(rebuilt, check(&mut cold, &fresh, (1, 0), 2));
    assert_eq!(check(&mut rig, &frame, (0, 1), 2), rebuilt);
}

fn resident_albedo(rig: &mut Rig, frame: &mut OffscreenFrame) {
    upload_albedo(rig);
    use_albedo(frame, ALBEDO);
}

#[test]
fn an_unset_texture_replays_until_a_global_names_a_resident_source() {
    fn set_global(rig: &mut Rig, frame: &mut OffscreenFrame) {
        upload_albedo(rig);
        Arc::make_mut(&mut frame.globals).values.textures.insert(
            "_Albedo".to_owned(),
            TextureInput {
                texture: ALBEDO,
                sampler: None,
            },
        );
    }

    let mut rig = noop();
    let mut frame = textured(&mut rig);
    let initial = check(&mut rig, &frame, (1, 0), 1);
    assert_eq!(initial.lists[0].missing_texture, 1);
    assert_eq!(
        initial.textures,
        [MissingTextureDraws {
            texture: "_Albedo".to_owned(),
            draws: 1
        }]
    );
    assert_eq!(check(&mut rig, &frame, (0, 1), 1), initial);

    let rebuilt = matches_cold_after(&mut rig, &mut frame, textured, set_global);
    assert!(rebuilt.textures.is_empty());
}

#[test]
fn a_named_nonresident_texture_refuses_at_the_list_record() {
    let mut rig = noop();
    let mut frame = textured(&mut rig);
    resident_albedo(&mut rig, &mut frame);
    let initial = check(&mut rig, &frame, (1, 0), 2);
    assert_eq!(check(&mut rig, &frame, (0, 1), 2), initial);
    assert!(
        rig.state
            .release_source_texture(&mut rig.runtime, ALBEDO)
            .is_some()
    );
    let Err(refusal) = rig.state.build(&mut rig.runtime, &rig.arena, &frame) else {
        panic!("the list sampled a nonresident texture");
    };
    assert_eq!(refusal.record, Some(1));
    assert!(
        matches!(refusal.error, OffscreenError::UnknownTexture(id) if id == ALBEDO),
        "{refusal:?}"
    );
}

fn missing_position(rig: &mut Rig) -> OffscreenFrame {
    let mut frame = fixture(rig, alpha());
    let mut bare = quad(0.5);
    bare.channels.retain(|channel| channel.source != POSITION);
    rig.state
        .set_mesh(&mut rig.runtime, NEAR_QUAD, &bare)
        .unwrap();
    frame.renderers.get_mut(&RendererId(2)).unwrap().mesh = NEAR_QUAD;
    frame
}

#[test]
fn a_missing_channel_replays_until_the_same_mesh_id_gets_the_channel() {
    let mut rig = noop();
    let mut frame = missing_position(&mut rig);
    let initial = check(&mut rig, &frame, (1, 0), 1);
    assert_eq!(initial.lists[0].missing_channel, 1);
    assert_eq!(
        initial.channels,
        [MissingChannelDraws {
            channel: POSITION,
            input: 0,
            draws: 1
        }]
    );
    assert_eq!(check(&mut rig, &frame, (0, 1), 1), initial);
    let rebuilt = matches_cold_after(&mut rig, &mut frame, missing_position, |rig, _| {
        rig.state
            .set_mesh(&mut rig.runtime, NEAR_QUAD, &quad(0.5))
            .unwrap();
    });
    assert!(rebuilt.channels.is_empty());
}

fn late_missing_position(rig: &mut Rig) -> OffscreenFrame {
    let mut frame = missing_position(rig);
    let Record::Draws(list) = &mut frame.records[1] else {
        unreachable!()
    };
    Arc::make_mut(list).draws.reverse();
    // Each 16-byte block opens a buffer so the budget is independent of device alignment.
    let alignment = u64::from(rig.gpu.device.limits().min_uniform_buffer_offset_alignment);
    rig.state.set_constants_limit(alignment.max(16));
    frame
}

fn check_budget_refusal(rig: &mut Rig, frame: &OffscreenFrame) {
    rig.state.set_constants_total_limit(32);
    let Err(refusal) = rig.state.build(&mut rig.runtime, &rig.arena, frame) else {
        panic!("the skipped draw's first tentative block exceeded the budget");
    };
    assert_eq!(refusal.record, Some(1));
    assert!(
        matches!(
            refusal.error,
            OffscreenError::ConstantsOverBudget {
                needed: 48,
                budget: 32
            }
        ),
        "{refusal:?}"
    );
}

#[test]
fn a_replayed_skip_must_fit_its_tentative_constants_before_rollback() {
    let mut warm = noop();
    let frame = late_missing_position(&mut warm);
    let initial = check(&mut warm, &frame, (1, 0), 1);
    assert_eq!(initial.lists[0].missing_channel, 1);
    assert_eq!(initial.constants.bytes, 32);
    assert_eq!((initial.constants.blocks, initial.constants.shared), (4, 0));
    assert_eq!(check(&mut warm, &frame, (0, 1), 1), initial);

    let mut cold = noop();
    let cold_frame = late_missing_position(&mut cold);
    check_budget_refusal(&mut cold, &cold_frame);
    check_budget_refusal(&mut warm, &frame);
}

fn missing_buffer(rig: &mut Rig) -> OffscreenFrame {
    let mut frame = fixture(rig, alpha());
    frame.materials.get_mut(&SKIPPED_MATERIAL).unwrap().shader = Some(SKIPPED_SHADER);
    rig.state
        .add_shader(SKIPPED_SHADER, reading("read", COLORS, VERTEX));
    frame
}

#[test]
fn a_missing_buffer_replays_until_a_layer_names_it() {
    let mut rig = noop();
    let mut frame = missing_buffer(&mut rig);
    let initial = check(&mut rig, &frame, (1, 0), 1);
    assert_eq!(
        initial.buffers,
        [MissingBufferDraws {
            buffer: PROPERTIES.to_owned(),
            draws: 1
        }]
    );
    assert_eq!(check(&mut rig, &frame, (0, 1), 1), initial);
    let rebuilt = matches_cold_after(&mut rig, &mut frame, missing_buffer, |rig, frame| {
        let handle = rig
            .runtime
            .create_buffer("test properties", &[0; 16])
            .unwrap();
        skipped_properties(frame)
            .buffers
            .insert(PROPERTIES.to_owned(), handle);
    });
    assert!(rebuilt.buffers.is_empty());
}

fn feedback(rig: &mut Rig) -> OffscreenFrame {
    let mut frame = textured(rig);
    use_albedo(&mut frame, TARGET);
    frame
}

#[test]
fn feedback_replays_until_the_draw_samples_a_different_allocation() {
    let mut rig = noop();
    let mut frame = feedback(&mut rig);
    let initial = check(&mut rig, &frame, (1, 0), 1);
    assert_eq!(initial.lists[0].feedback_loop, 1);
    assert_eq!(
        initial.feedback,
        [FeedbackLoopDraws {
            texture: TARGET,
            draws: 1
        }]
    );
    assert_eq!(check(&mut rig, &frame, (0, 1), 1), initial);
    let rebuilt = matches_cold_after(&mut rig, &mut frame, feedback, resident_albedo);
    assert!(rebuilt.feedback.is_empty());
}

fn matches_cold_after(
    rig: &mut Rig,
    frame: &mut OffscreenFrame,
    fixture: impl FnOnce(&mut Rig) -> OffscreenFrame,
    change: impl Fn(&mut Rig, &mut OffscreenFrame),
) -> Build {
    change(rig, frame);
    let rebuilt = check(rig, frame, (1, 0), 2);
    let mut cold = noop();
    let mut cold_frame = fixture(&mut cold);
    change(&mut cold, &mut cold_frame);
    assert_eq!(rebuilt, check(&mut cold, &cold_frame, (1, 0), 2));
    assert_eq!(check(rig, frame, (0, 1), 2), rebuilt);
    rebuilt
}
