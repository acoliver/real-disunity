//! Global records and frame globals invalidate only the lists that read changed inputs.

use worldrunner_render_post::contracts::{AllocationKey, BufferUseKind, TypedWork};
use worldrunner_render_program::layers::TextureInput;
use worldrunner_render_program::properties::PropertySet;
use worldrunner_render_program::sampler::{Filter, SamplerState, Wrap};
use worldrunner_render_program::unity::offscreen::ReplayMetrics;
use worldrunner_render_program::unity::synthetic::dots::ambient_dots_passes;
use worldrunner_render_program::unity::synthetic::shaders::{
    TINT, no_cull, tint_parameters, two_passes, variant,
};
use worldrunner_render_program::unity::synthetic::{
    PassSpec, SyntheticShader, VERTEX, constant_buffer, shader, vector_member,
};

use super::super::super::camera::SHADER;
use super::super::super::dots_instances::{dots_frame, dots_item, instance_data};
use super::super::super::{
    buffers,
    constants::tint,
    rig::{layer, source},
};
use super::super::ALBEDO;
use super::{
    BuildMetrics, GlobalState, MaterialId, OffscreenFrame, OffscreenOperations, PassSelector,
    PropertyLayer, PropertyValue, Record, Rig, TARGET, alpha, item, list, lists_frame, masked,
    measured, noop, upload_bytes,
};
use std::sync::Arc;
use worldrunner_render_program::unity::shader::ProgramShader;

fn state(frame: &mut OffscreenFrame) -> &mut GlobalState {
    Arc::make_mut(&mut frame.globals)
}

fn unread(state: &mut GlobalState) {
    state
        .values
        .values
        .set("_Unread", PropertyValue::Vector([2.0; 4]));
    state.values.textures.insert(
        "_Unread".to_owned(),
        TextureInput {
            texture: ALBEDO,
            sampler: None,
        },
    );
}

fn install(rig: &mut Rig, synthetic: SyntheticShader) {
    rig.state.add_shader(
        SHADER,
        ProgramShader::new(synthetic.shader, synthetic.chunks).unwrap(),
    );
}

fn check<T>(
    rig: &mut Rig,
    frame: &OffscreenFrame,
    (built, replayed, stamp): (u64, u64, ReplayMetrics),
    inspect: impl FnOnce(&OffscreenOperations) -> T,
) -> T {
    let before = rig.runtime.stats();
    let metrics = BuildMetrics::default();
    let operations = rig
        .state
        .build_measured(&mut rig.runtime, &rig.arena, frame, Some(&metrics))
        .unwrap();
    let result = inspect(&operations);
    drop(operations);
    let after = rig.runtime.stats();
    let actual = metrics.replay.get();
    assert_eq!(actual, stamp);
    assert_eq!(
        actual.stamp_globals_reads
            + actual.stamp_globals_rest
            + actual.stamp_globals_no_plan
            + actual.stamp_globals_repack
            + actual.stamp_globals_effects,
        actual.stamp_globals
    );

    assert_eq!(after.lists_built - before.lists_built, built);
    assert_eq!(after.lists_replayed - before.lists_replayed, replayed);
    assert_eq!(metrics.records_reused.get() as u64, replayed);
    result
}

fn verdict(eligible: usize, stamp_globals: usize, global_diffs: usize) -> ReplayMetrics {
    ReplayMetrics {
        eligible,
        stamp_globals,
        stamp_globals_reads: stamp_globals,
        global_diffs,
        ..ReplayMetrics::default()
    }
}

fn replay_counts(rig: &mut Rig, frame: &OffscreenFrame) -> ReplayMetrics {
    let metrics = BuildMetrics::default();
    drop(
        rig.state
            .build_measured(&mut rig.runtime, &rig.arena, frame, Some(&metrics))
            .unwrap(),
    );
    metrics.replay.get()
}

fn fresh(rig: &mut Rig, frame: &OffscreenFrame) -> Vec<Vec<u8>> {
    let first = measured(rig, frame);
    assert_eq!(first.outcome.replayed, 0);
    assert!(first.outcome.planned_draws > 0);
    first.uploads
}

#[test]
fn unrelated_record_globals_replay_whole_lists() {
    let mut rig = noop();
    let mut frame = lists_frame(&mut rig);
    let first = fresh(&mut rig, &frame);
    let Record::Globals(globals) = &mut frame.records[0] else {
        unreachable!()
    };
    unread(Arc::make_mut(globals));
    assert_eq!(
        check(&mut rig, &frame, (0, 3, verdict(3, 0, 2)), upload_bytes),
        first
    );
}

fn install_constant_reader(rig: &mut Rig, constant: &str, member: &str) {
    let mut params = tint_parameters();
    params.constant_buffers[0] = constant_buffer(constant, 16, vec![vector_member(member, 0)]);
    params.bindings[0].name = constant.into();
    install(
        rig,
        no_cull(shader(
            &[],
            &[PassSpec {
                tags: vec![("LIGHTMODE", "Alpha")],
                variants: vec![variant(&[], TINT, "fs_main", params)],
            }],
        )),
    );
}

fn named_tint_frame(rig: &mut Rig, constant: &str) -> OffscreenFrame {
    let mut frame = lists_frame(rig);
    install_constant_reader(rig, constant, "_Tint");
    let reader = frame.materials.get_mut(&MaterialId(3)).unwrap();
    reader.properties = PropertyLayer::default();
    tint(&mut reader.below_globals, 0.75);
    // Both lists share the same globals pair; the first has a material override.
    frame.records = vec![frame.records[1].clone(), frame.records[4].clone()];
    frame
}

fn repacked(eligible: usize, repacked: usize, global_diffs: usize) -> ReplayMetrics {
    ReplayMetrics {
        eligible,
        repacked,
        global_diffs,
        ..ReplayMetrics::default()
    }
}

fn tint_transition(constant: &str) {
    let mut rig = noop();
    let mut frame = named_tint_frame(&mut rig, constant);
    let mut cold = noop();
    named_tint_frame(&mut cold, constant);
    let first = fresh(&mut rig, &frame);
    // The read starts absent and the material's below-globals default wins. A changed value of a
    // global the list reads keeps the operation and packs its constants again.
    tint(&mut state(&mut frame).values, 0.0);
    let positive = check(&mut rig, &frame, (0, 2, repacked(2, 1, 1)), upload_bytes);
    assert_ne!(positive, first);
    // The list Arcs stay identical even though a named read changes bitwise.
    tint(&mut state(&mut frame).values, -0.0);
    let negative = check(&mut rig, &frame, (0, 2, repacked(2, 1, 1)), upload_bytes);
    assert_ne!(negative, positive);
    assert_eq!(negative, fresh(&mut cold, &frame));
    assert_eq!(
        check(&mut rig, &frame, (0, 2, verdict(2, 0, 1)), upload_bytes),
        negative
    );
}

#[test]
fn pglobals_reads_are_bit_exact_even_for_the_same_list_arc() {
    tint_transition("PGlobalsRetained");
}

#[test]
fn ordinary_uniform_fallback_reads_are_bit_exact_even_for_the_same_list_arc() {
    tint_transition("Material");
}

fn texture_frame(rig: &mut Rig) -> OffscreenFrame {
    let mut frame = lists_frame(rig);
    frame.records = vec![frame.records[1].clone(), frame.records[3].clone()];
    frame
        .materials
        .get_mut(&MaterialId(2))
        .unwrap()
        .properties
        .textures
        .clear();
    rig.state
        .set_texture(&mut rig.runtime, &source(20, [1, 1], vec![128; 4]))
        .unwrap();
    frame
}

fn albedo(frame: &mut OffscreenFrame, texture: u64, sampler: Option<SamplerState>) {
    state(frame).values.textures.insert(
        "_Albedo".to_owned(),
        TextureInput {
            texture: super::TextureId(texture),
            sampler,
        },
    );
}

#[test]
fn global_texture_and_sampler_changes_rebuild_only_the_binding_reader() {
    let mut rig = noop();
    let mut frame = texture_frame(&mut rig);
    frame.undeclared_textures.d2 = Some(super::TextureId(20));
    let first = fresh(&mut rig, &frame);
    let sampler = SamplerState::new(Wrap::Repeat, Wrap::Clamp, Filter::Point);
    for (id, sampler) in [
        (ALBEDO.0, None),
        (ALBEDO.0, Some(sampler)),
        (20, Some(sampler)),
    ] {
        albedo(&mut frame, id, sampler);
        let before = rig.runtime.stats();
        let result = check(&mut rig, &frame, (1, 1, verdict(2, 1, 1)), upload_bytes);
        assert_eq!(result, first);
        assert_eq!(
            rig.runtime.stats().bind_groups_built - before.bind_groups_built,
            1
        );
    }
}

const LARGE_G: super::TextureId = super::TextureId(20);
const TEXEL_SIZE: &str = "_G_TexelSize";

fn texel_frame(rig: &mut Rig, texture: super::TextureId) -> OffscreenFrame {
    let mut frame = lists_frame(rig);
    // Rename the tint member without declaring a sampled texture in the pass.
    install_constant_reader(rig, "Material", TEXEL_SIZE);
    rig.state
        .set_texture(&mut rig.runtime, &source(LARGE_G.0, [4, 2], vec![255; 32]))
        .unwrap();
    let mut overridden = item(1, alpha());
    overridden.per_draw = Arc::new(layer(&[(TEXEL_SIZE, [0.125, 0.25, 8.0, 4.0])]));
    let view = Arc::default();
    frame.records = vec![
        list(TARGET, &view, vec![overridden]),
        list(TARGET, &view, vec![item(3, alpha())]),
    ];
    global_g(&mut frame, texture);
    frame
}

fn global_g(frame: &mut OffscreenFrame, texture: super::TextureId) {
    state(frame).values.textures.insert(
        "_G".to_owned(),
        TextureInput {
            texture,
            sampler: None,
        },
    );
}

#[test]
fn a_rebound_unsampled_global_rebuilds_only_the_texel_size_reader() {
    let mut rig = noop();
    let mut frame = texel_frame(&mut rig, ALBEDO);
    let first = fresh(&mut rig, &frame);
    global_g(&mut frame, LARGE_G);
    let changed = check(&mut rig, &frame, (1, 1, verdict(2, 1, 1)), upload_bytes);
    assert_ne!(changed, first);
    let mut cold = noop();
    let cold_frame = texel_frame(&mut cold, LARGE_G);
    assert_eq!(changed, fresh(&mut cold, &cold_frame));
}

const SH_AR: &str = "unity_SHAr";

fn ambient_frame(rig: &mut Rig) -> OffscreenFrame {
    let data = instance_data(rig, &[0, 1, 2], 3, 0);
    let reader = dots_item(&data, vec![0, 1, 2]);
    let mut overridden = reader.clone();
    overridden.per_draw = Arc::new(layer(&[(SH_AR, [0.0, 0.0, 0.0, 0.75])]));
    let synthetic = ambient_dots_passes(2);
    let program = ProgramShader::new(synthetic.shader, synthetic.chunks).unwrap();
    let mut frame = dots_frame(rig, program, 3, vec![overridden]);
    frame
        .records
        .push(list(TARGET, &Arc::default(), vec![reader]));
    frame
}

fn ambient_globals(frame: &mut OffscreenFrame, alias: Option<f32>, direct: f32) {
    let mut values = layer(&[("unity_DOTS_SHAr", [0.0, 0.0, 0.0, direct])]).values;
    if let Some(alpha) = alias {
        values.set(SH_AR, PropertyValue::Vector([0.0, 0.0, 0.0, alpha]));
    }
    state(frame).values.values = values;
}

#[test]
fn a_changed_dots_ambient_global_repacks_only_the_list_without_a_draw_override() {
    let mut rig = noop();
    let mut frame = ambient_frame(&mut rig);
    ambient_globals(&mut frame, Some(0.25), 0.125);
    let first = measured(&mut rig, &frame);
    assert_eq!(first.lists.len(), 2);
    assert!(first.lists.iter().all(|list| list.drawn == 2));
    let mut previous = first.uploads.clone();
    // The builtin that beats a member decides which values the list reads, so a builtin that
    // appears or goes is planned again, and a changed value of one that stays is packed again.
    for (alias, direct, expected) in [
        (Some(0.5), 0.125, (0, 2, repacked(2, 1, 1))),
        (None, 0.125, (1, 1, verdict(2, 1, 1))),
        (None, 0.375, (0, 2, repacked(2, 1, 1))),
        (Some(0.25), 0.375, (1, 1, verdict(2, 1, 1))),
    ] {
        ambient_globals(&mut frame, alias, direct);
        let changed = check(&mut rig, &frame, expected, upload_bytes);
        assert_ne!(changed, previous);
        let mut cold = noop();
        let mut cold_frame = ambient_frame(&mut cold);
        ambient_globals(&mut cold_frame, alias, direct);
        assert_eq!(changed, fresh(&mut cold, &cold_frame));
        previous = changed;
    }
    assert_eq!(previous, first.uploads);
}

#[test]
fn an_incomplete_list_checks_all_globals_and_replans_a_newly_supplied_texture() {
    let mut rig = noop();
    let mut frame = texture_frame(&mut rig);
    let first = measured(&mut rig, &frame);
    assert_eq!(first.lists[1].missing_texture, 1);
    unread(state(&mut frame));
    let warm = check(
        &mut rig,
        &frame,
        (1, 1, verdict(2, 1, 1)),
        OffscreenOperations::list_draws,
    );
    assert_eq!(warm, first.lists);
    albedo(&mut frame, ALBEDO.0, None);
    let filled = check(
        &mut rig,
        &frame,
        (1, 1, verdict(2, 1, 1)),
        OffscreenOperations::list_draws,
    );
    assert_eq!((filled[1].drawn, filled[1].missing_texture), (1, 0));
}

#[test]
fn an_unmatched_item_keeps_its_lists_globals_check_conservative() {
    let mut rig = noop();
    let mut frame = lists_frame(&mut rig);
    frame.records = vec![list(
        TARGET,
        &Arc::default(),
        vec![item(1, alpha()), item(3, PassSelector::Index(9))],
    )];
    let first = measured(&mut rig, &frame);
    assert_eq!((first.lists[0].drawn, first.lists[0].unmatched), (1, 1));
    unread(state(&mut frame));
    assert_eq!(
        check(
            &mut rig,
            &frame,
            (1, 0, verdict(1, 1, 1)),
            OffscreenOperations::list_draws
        ),
        first.lists
    );
}

fn storage(operations: &OffscreenOperations) -> AllocationKey {
    operations
        .operations()
        .iter()
        .filter(|op| matches!(op.work, TypedWork::Draws { .. }))
        .flat_map(|op| &op.buffers)
        .find(|usage| usage.kind == BufferUseKind::Storage)
        .expect("draw declares the global buffer")
        .view
        .allocation()
}

#[test]
fn global_buffer_reads_rebuild_on_rebinding_and_ignore_other_buffer_names() {
    let mut rig = noop();
    let program = buffers::reading("read", "array<vec4<f32>>", VERTEX);
    let mut draw = item(1, buffers::alpha());
    draw.material = Some(MaterialId(1));
    let mut frame = buffers::frame(&mut rig, program, vec![buffers::bare()], vec![draw]);
    let a = rig.runtime.create_buffer("first", &[0; 64]).unwrap();
    let b = rig.runtime.create_buffer("second", &[1; 64]).unwrap();
    state(&mut frame)
        .values
        .buffers
        .insert("_Properties".to_owned(), a);
    let first = storage(&rig.build(&frame).unwrap());
    state(&mut frame)
        .values
        .buffers
        .insert("_Unread".to_owned(), b);
    assert_eq!(
        check(&mut rig, &frame, (0, 1, verdict(1, 0, 1)), storage),
        first
    );
    state(&mut frame)
        .values
        .buffers
        .insert("_Properties".to_owned(), b);
    assert_ne!(
        check(&mut rig, &frame, (1, 0, verdict(1, 1, 1)), storage),
        first
    );
}

#[test]
fn the_globals_reason_precedes_a_target_change_for_a_read_state_name() {
    let mut rig = noop();
    let mut frame = lists_frame(&mut rig);
    frame.records.truncate(2);
    fresh(&mut rig, &frame);
    frame.records[0] = Record::Globals(masked(0.0));
    frame.render_textures[0].size = [12, 8];
    check(&mut rig, &frame, (1, 0, verdict(1, 1, 1)), |_| {});
}

#[test]
fn only_keywords_that_can_change_variant_choice_reject_replay() {
    let mut rig = noop();
    let mut frame = lists_frame(&mut rig);
    install(&mut rig, no_cull(two_passes()));
    frame.records = vec![frame.records[1].clone()];
    fresh(&mut rig, &frame);
    state(&mut frame).keywords.push("UNUSED".to_owned());
    check(&mut rig, &frame, (0, 1, verdict(1, 0, 1)), |_| {});
    state(&mut frame).keywords.push("K_BLUER".to_owned());
    assert_eq!(
        check(
            &mut rig,
            &frame,
            (1, 0, verdict(1, 1, 1)),
            OffscreenOperations::programs_built
        ),
        1
    );
}

#[test]
fn a_repacked_list_plans_no_draw_and_matches_a_cold_build_of_the_frame() {
    let mut rig = noop();
    let mut frame = named_tint_frame(&mut rig, "PGlobalsRetained");
    fresh(&mut rig, &frame);
    let mut cold = noop();
    for value in [0.25, 0.5] {
        tint(&mut state(&mut frame).values, value);
        let warm = measured(&mut rig, &frame);
        assert_eq!((warm.outcome.built, warm.outcome.planned_draws), (0, 0));
        assert_eq!((warm.outcome.selected, warm.outcome.replayed), (0, 2));
        named_tint_frame(&mut cold, "PGlobalsRetained");
        assert_eq!(warm.uploads, fresh(&mut cold, &frame));
        cold = noop();
    }
}

#[test]
fn a_repack_is_refused_when_a_material_changes_with_the_global() {
    let mut rig = noop();
    let mut frame = named_tint_frame(&mut rig, "PGlobalsRetained");
    fresh(&mut rig, &frame);
    tint(&mut state(&mut frame).values, 0.25);
    frame
        .materials
        .get_mut(&MaterialId(3))
        .unwrap()
        .render_queue += 1;
    let stamp = ReplayMetrics {
        eligible: 2,
        stamp_globals: 1,
        stamp_globals_rest: 1,
        global_diffs: 1,
        ..ReplayMetrics::default()
    };
    check(&mut rig, &frame, (1, 1, stamp), |_| {});
}

#[test]
fn an_unread_value_change_is_a_plain_replay_not_a_repack() {
    let mut rig = noop();
    let mut frame = named_tint_frame(&mut rig, "PGlobalsRetained");
    fresh(&mut rig, &frame);
    unread(state(&mut frame));
    check(&mut rig, &frame, (0, 2, verdict(2, 0, 1)), |_| {});
}

#[test]
fn a_repack_that_would_share_a_slice_with_an_earlier_block_is_planned_afresh() {
    let mut rig = noop();
    let mut frame = named_tint_frame(&mut rig, "Material");
    fresh(&mut rig, &frame);
    // The first list's own tint is this value, so a cold build puts the second list's block in
    // the first one's slice. The block of the second list was placed on its own.
    state(&mut frame)
        .values
        .values
        .set("_Tint", PropertyValue::Vector([0.5, 0.0, 0.0, 1.0]));
    let mut cold = noop();
    named_tint_frame(&mut cold, "Material");
    let planned = check(
        &mut rig,
        &frame,
        (
            1,
            1,
            ReplayMetrics {
                eligible: 2,
                stamp_globals: 1,
                stamp_globals_effects: 1,
                global_diffs: 1,
                ..ReplayMetrics::default()
            },
        ),
        upload_bytes,
    );
    assert_eq!(planned, fresh(&mut cold, &frame));
}

const LIGHT_DATA: &str = "unity_LightData";

fn light_frame(rig: &mut Rig) -> OffscreenFrame {
    let data = instance_data(rig, &[0, 1, 2], 3, 0);
    let item = dots_item(&data, vec![0, 1, 2]);
    let synthetic = worldrunner_render_program::unity::synthetic::dots::lit_dots_passes(2);
    let program = ProgramShader::new(synthetic.shader, synthetic.chunks).unwrap();
    dots_frame(rig, program, 3, vec![item])
}

fn draw_light(frame: &mut OffscreenFrame, value: Option<f32>) {
    let Record::Draws(list) = &mut frame.records[1] else {
        unreachable!()
    };
    let item = &mut Arc::make_mut(list).draws[0];
    let mut values = PropertyLayer::default();
    if let Some(z) = value {
        values
            .values
            .set(LIGHT_DATA, PropertyValue::Vector([0.0, 0.0, z, 0.0]));
    }
    item.per_draw = Arc::new(values);
}

fn global_light(frame: &mut OffscreenFrame, value: Option<f32>) {
    let globals = &mut state(frame).values.values;
    let mut values = PropertySet::new();
    for (name, held) in globals.iter().filter(|(name, _)| *name != LIGHT_DATA) {
        values.set(name, held.clone());
    }
    if let Some(z) = value {
        values.set(LIGHT_DATA, PropertyValue::Vector([0.0, 0.0, z, 0.0]));
    }
    *globals = values;
}

/// The indexes of the uploaded visible entries that carry the main-light bit.
fn lit_entries(uploads: &[Vec<u8>]) -> Vec<i32> {
    uploads
        .iter()
        .flat_map(|upload| upload.chunks_exact(16))
        .filter_map(|bytes| {
            let words: [i32; 4] = std::array::from_fn(|index| {
                let start = index * 4;
                i32::from_le_bytes(bytes[start..start + 4].try_into().unwrap())
            });
            (words[1..] == [0, 0, 16]).then_some(words[0])
        })
        .collect()
}

#[test]
fn dots_visibility_carries_only_the_draws_main_light_bit() {
    for (light, lit) in [(0.0, vec![]), (1.0, vec![0, 1, 2])] {
        let mut rig = noop();
        let mut frame = light_frame(&mut rig);
        draw_light(&mut frame, Some(light));
        assert_eq!(lit_entries(&fresh(&mut rig, &frame)), lit, "light {light}");
    }
}

#[test]
fn a_per_draw_light_change_replays_visibility_like_a_fresh_build() {
    let mut rig = noop();
    let mut frame = light_frame(&mut rig);
    draw_light(&mut frame, Some(0.0));
    measured(&mut rig, &frame);
    draw_light(&mut frame, Some(1.0));
    let changed = check(&mut rig, &frame, (0, 1, repacked(1, 1, 1)), upload_bytes);
    let mut fresh_rig = noop();
    let mut fresh_frame = light_frame(&mut fresh_rig);
    draw_light(&mut fresh_frame, Some(1.0));
    assert_eq!(changed, fresh(&mut fresh_rig, &fresh_frame));
}

#[test]
fn a_global_light_change_repacks_visibility_like_a_fresh_build() {
    let mut rig = noop();
    let mut frame = light_frame(&mut rig);
    global_light(&mut frame, Some(0.0));
    fresh(&mut rig, &frame);
    for value in [Some(1.0), Some(0.0), Some(1.0), None, Some(1.0)] {
        global_light(&mut frame, value);
        let changed = check(&mut rig, &frame, (0, 1, repacked(1, 1, 1)), upload_bytes);
        let mut fresh_rig = noop();
        let mut fresh_frame = light_frame(&mut fresh_rig);
        global_light(&mut fresh_frame, value);
        assert_eq!(changed, fresh(&mut fresh_rig, &fresh_frame), "{value:?}");
    }
}

#[test]
fn a_global_the_draws_light_hides_replays_without_a_repack() {
    let mut rig = noop();
    let mut frame = light_frame(&mut rig);
    draw_light(&mut frame, Some(1.0));
    let cold = fresh(&mut rig, &frame);
    global_light(&mut frame, Some(0.0));
    let hidden = check(&mut rig, &frame, (0, 1, verdict(1, 0, 1)), upload_bytes);
    assert_eq!(hidden, cold);
    unread(state(&mut frame));
    let unrelated = check(&mut rig, &frame, (0, 1, verdict(1, 0, 1)), upload_bytes);
    assert_eq!(unrelated, cold);
}

#[test]
fn exact_lists_adopt_globals_after_a_sibling_repack() {
    let mut rig = noop();
    let mut frame = named_tint_frame(&mut rig, "PGlobalsRetained");
    fresh(&mut rig, &frame);
    tint(&mut state(&mut frame).values, 0.25);
    assert_eq!(replay_counts(&mut rig, &frame).global_diffs, 1);
    tint(&mut state(&mut frame).values, 0.5);
    assert_eq!(replay_counts(&mut rig, &frame).global_diffs, 1);
}

#[test]
fn exact_adoption_keeps_a_later_read_change_equal_to_a_cold_build() {
    let mut rig = noop();
    let mut frame = named_tint_frame(&mut rig, "PGlobalsRetained");
    state(&mut frame).revision = 3;
    fresh(&mut rig, &frame);
    unread(state(&mut frame));
    state(&mut frame).revision = 4;
    assert_eq!(replay_counts(&mut rig, &frame).global_diffs, 1);
    assert_eq!(replay_counts(&mut rig, &frame).global_diffs, 0);
    state(&mut frame).revision = 5;
    tint(&mut state(&mut frame).values, 0.25);
    let warm = measured(&mut rig, &frame);
    let mut cold = noop();
    let mut cold_frame = named_tint_frame(&mut cold, "PGlobalsRetained");
    tint(&mut state(&mut cold_frame).values, 0.25);
    unread(state(&mut cold_frame));
    assert_eq!(warm.uploads, fresh(&mut cold, &cold_frame));
}

#[test]
fn same_nonzero_global_revision_reuses_adopted_stamp() {
    let mut rig = noop();
    let mut frame = named_tint_frame(&mut rig, "PGlobalsRetained");
    state(&mut frame).revision = 3;
    fresh(&mut rig, &frame);
    unread(state(&mut frame));
    state(&mut frame).revision = 4;
    assert_eq!(replay_counts(&mut rig, &frame).global_diffs, 1);
    assert_eq!(replay_counts(&mut rig, &frame).global_diffs, 0);
}

#[test]
fn failed_build_does_not_adopt_exact_lists_globals() {
    let mut rig = noop();
    let mut frame = named_tint_frame(&mut rig, "PGlobalsRetained");
    state(&mut frame).revision = 3;
    fresh(&mut rig, &frame);
    unread(state(&mut frame));
    state(&mut frame).revision = 4;
    let mut failed = frame.clone();
    failed.records.push(Record::GenerateMips {
        texture: worldrunner_render_program::ids::TextureId(999),
    });
    let error = match rig
        .state
        .build_measured(&mut rig.runtime, &rig.arena, &failed, None)
    {
        Err(error) => error,
        Ok(_) => panic!("unknown texture should fail after visiting the retained lists"),
    };
    assert_eq!(error.record, Some(failed.records.len() - 1));
    assert!(matches!(
        error.error,
        worldrunner_render_program::unity::offscreen::OffscreenError::UnknownTexture(id)
            if id == worldrunner_render_program::ids::TextureId(999)
    ));
    assert_eq!(replay_counts(&mut rig, &frame).global_diffs, 1);
}
