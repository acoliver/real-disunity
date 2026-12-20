//! Counts-only warm planning characterization used for the chunk 9 release measurement.

use std::collections::BTreeSet;
use std::sync::Arc;

use worldrunner_render_program::ids::{MaterialId, MeshId, RendererId};
use worldrunner_render_program::runtime::RuntimeStats;
use worldrunner_render_program::unity::offscreen::frame::OffscreenFrame;
use worldrunner_render_program::unity::offscreen::{BuildMetrics, MissingChannelDraws};

use super::camera::SHADER;
use super::camera::{CAMERA, LEFT, halves, material, renderer};
use super::rig::source;
use super::rig::{QUAD, Rig, quad};
use worldrunner_render_program::ids::TextureId;
use worldrunner_render_program::layers::TextureInput;
use worldrunner_render_program::properties::PropertyValue;
use worldrunner_render_program::sampler::{Filter, SamplerState, Wrap};
use worldrunner_render_program::unity::shader::{PassSelector, ProgramShader};
use worldrunner_render_program::unity::synthetic::shaders::{
    ALBEDO, albedo_parameters, no_cull, variant,
};
use worldrunner_render_program::unity::synthetic::{
    FRAGMENT, PassSpec, binding, constant_buffer, shader, slot, vector_member,
};
use worldrunner_unity_serialized::shader_parameters::ResourceKind;

fn install_bench_shader(rig: &mut Rig, frame: &mut OffscreenFrame) {
    let mut parameters = albedo_parameters();
    let name = "PGlobalsBench";
    parameters.constant_buffers.push(constant_buffer(
        name,
        32,
        vec![
            vector_member("_Time", 0),
            vector_member("_WorldSpaceCameraPos", 16),
        ],
    ));
    parameters.bindings.push(binding(
        name,
        slot(0, 4, FRAGMENT),
        ResourceKind::ConstantBuffer,
    ));
    let wgsl = String::from(ALBEDO).replace(
        "* material.tint;",
        "* material.tint + (bench.clock + bench.eye) * 0.0001;",
    ) + "\nstruct PGlobalsBench { clock: vec4<f32>, eye: vec4<f32> }\n@group(0) @binding(4) var<uniform> bench: PGlobalsBench;";
    let shader = no_cull(shader(
        &[],
        &[PassSpec {
            tags: Vec::new(),
            variants: vec![variant(&[], &wgsl, "fs_shifted", parameters)],
        }],
    ));
    rig.state.add_shader(
        SHADER,
        ProgramShader::new(shader.shader, shader.chunks).unwrap(),
    );
    frame.cameras.get_mut(&CAMERA).unwrap().pass = PassSelector::Index(0);
}

fn bench_texture(rig: &mut Rig, id: u64) -> TextureInput {
    let texture = TextureId(100 + id);
    rig.state
        .set_texture(
            &mut rig.runtime,
            &source(
                texture.0,
                [1, 1],
                vec![u8::try_from(id).unwrap(), 255, 127, 255],
            ),
        )
        .unwrap();
    TextureInput {
        texture,
        sampler: None,
    }
}

fn move_view(frame: &mut OffscreenFrame, tick: u16) {
    let time = f32::from(tick);
    std::sync::Arc::make_mut(&mut frame.globals)
        .values
        .values
        .set("_Time", PropertyValue::Vector([time; 4]));
    frame.cameras.get_mut(&CAMERA).unwrap().values.values.set(
        "_WorldSpaceCameraPos",
        PropertyValue::Vector([time, time + 1.0, time + 2.0, 1.0]),
    );
}

const DRAW_COUNT: u16 = 2_500;
const MATERIAL_COUNT: u16 = 50;
const MESH_COUNT: u16 = 20;

fn fixture(rig: &mut Rig) -> OffscreenFrame {
    let mut frame = halves(rig, 1 << LEFT);
    install_bench_shader(rig, &mut frame);
    frame.materials.clear();
    frame.renderers.clear();
    for mesh in 0..MESH_COUNT {
        rig.state
            .set_mesh(&mut rig.runtime, MeshId(u64::from(mesh + 1)), &quad(0.5))
            .unwrap();
    }
    for material_id in 1..=MATERIAL_COUNT {
        let tint = [
            f32::from(material_id) / f32::from(MATERIAL_COUNT),
            0.25,
            0.5,
            1.0,
        ];
        let mut material = material(tint, 2000);
        material.properties.textures.insert(
            "_Albedo".to_owned(),
            bench_texture(rig, u64::from(material_id)),
        );
        frame
            .materials
            .insert(MaterialId(u64::from(material_id)), material);
    }
    for draw in 1..=DRAW_COUNT {
        let material_id = (draw - 1) % MATERIAL_COUNT + 1;
        let mut item = renderer(u64::from(material_id), 1, [0.5, 1.0, 0.0, 0.0]);
        item.mesh = MeshId(u64::from((draw - 1) % MESH_COUNT + 1));
        frame.renderers.insert(RendererId(u64::from(draw)), item);
    }
    frame.cameras.get_mut(&CAMERA).unwrap().renderers = Arc::new(
        (1..=u64::from(DRAW_COUNT))
            .map(RendererId)
            .collect::<BTreeSet<_>>(),
    );
    assert_eq!(frame.renderers.len(), 2_500);
    assert_eq!(frame.materials.len(), 50);
    assert_eq!(u64::from(MESH_COUNT), QUAD.0 + 19);
    frame
}

fn measured(rig: &mut Rig, frame: &OffscreenFrame) -> BuildMetrics {
    let metrics = BuildMetrics::default();
    let operations = rig
        .state
        .build_measured(&mut rig.runtime, &rig.arena, frame, Some(&metrics))
        .unwrap();
    assert_eq!(operations.planned_draws(), usize::from(DRAW_COUNT));
    drop(operations);
    metrics
}

fn work(rig: &Rig, before: RuntimeStats) -> [u64; 4] {
    let after = rig.runtime.stats();
    [
        after.plans_selected - before.plans_selected,
        after.plans_reused - before.plans_reused,
        after.geometry_described - before.geometry_described,
        after.tracker_views_registered - before.tracker_views_registered,
    ]
}

#[test]
fn warm_plan_cost() {
    let mut rig = Rig::new();
    let mut frame = fixture(&mut rig);
    for tick in 0..2 {
        move_view(&mut frame, tick);
        measured(&mut rig, &frame);
    }
    let builds: u16 = std::env::var("CHUNK9_PLAN_BENCH_BUILDS")
        .ok()
        .map_or(1, |builds| builds.parse().unwrap());
    let mut exclusive = Vec::with_capacity(usize::from(builds));
    let mut finish = Vec::with_capacity(usize::from(builds));
    let mut registrations = 0;
    let mut views = 0;
    for tick in 0..builds {
        move_view(&mut frame, tick + 2);
        let before = rig.runtime.stats();
        let metrics = measured(&mut rig, &frame);
        assert_eq!(work(&rig, before)[0..3], [0, u64::from(DRAW_COUNT), 0]);
        assert_eq!(metrics.draw_plans_applied.get(), 0);
        assert_eq!(metrics.uniform_blocks_packed.get(), 1);
        assert_eq!(metrics.pipeline_key_hashes.get(), 0);
        assert_eq!(
            rig.runtime.stats().bind_groups_built - before.bind_groups_built,
            0
        );
        registrations += metrics.geometry_registrations.get();
        views += metrics.geometry_view_requests.get();
        exclusive.push(
            metrics
                .plan
                .get()
                .checked_sub(metrics.pack_constants.get())
                .unwrap(),
        );
        finish.push(metrics.finish.get());
    }
    exclusive.sort_unstable();
    finish.sort_unstable();
    let mid = exclusive.len() / 2;
    let median = (exclusive[mid] + exclusive[(exclusive.len() - 1) / 2]) / 2;
    let finish_median = (finish[mid] + finish[(finish.len() - 1) / 2]) / 2;
    eprintln!(
        "warm_plan_cost: builds={builds} draws={DRAW_COUNT} materials={MATERIAL_COUNT} meshes={MESH_COUNT} exclusive_plan={:.3} finish={:.3} us/draw geometry_registrations={registrations} geometry_view_requests={views}",
        median.as_secs_f64() * 1e6 / f64::from(DRAW_COUNT),
        finish_median.as_secs_f64() * 1e6 / f64::from(DRAW_COUNT)
    );
    assert!(registrations <= usize::from(builds) * usize::from(MESH_COUNT));
    assert!(views <= usize::from(builds) * usize::from(3 * MESH_COUNT));
}
/// The camera fixture with a texture-sampling shader, 50 materials each with its own source
/// texture and a count of renderers, so every draw binds its own texture group.
fn fingerprint_fixture(rig: &mut Rig, renderers: u16) -> OffscreenFrame {
    let mut frame = halves(rig, 1 << LEFT);
    rig.state.add_shader(SHADER, gamma_passes());
    frame.cameras.get_mut(&CAMERA).unwrap().pass = PassSelector::Index(0);
    for mesh in 0..MESH_COUNT {
        rig.state
            .set_mesh(&mut rig.runtime, MeshId(u64::from(mesh + 1)), &quad(0.5))
            .unwrap();
    }
    frame.materials.clear();
    frame.renderers.clear();
    for material_id in 1..=MATERIAL_COUNT {
        let tint = [
            f32::from(material_id) / f32::from(MATERIAL_COUNT),
            0.25,
            0.5,
            1.0,
        ];
        let mut material = material(tint, 2000);
        material.properties.textures.insert(
            "_Albedo".to_owned(),
            bench_texture(rig, u64::from(material_id)),
        );
        frame
            .materials
            .insert(MaterialId(u64::from(material_id)), material);
    }
    for draw in 1..=renderers {
        let material_id = (draw - 1) % MATERIAL_COUNT + 1;
        let mut item = renderer(u64::from(material_id), 1, [0.5, 1.0, 0.0, 0.0]);
        item.mesh = MeshId(u64::from((draw - 1) % MESH_COUNT + 1));
        frame.renderers.insert(RendererId(u64::from(draw)), item);
    }
    frame.cameras.get_mut(&CAMERA).unwrap().renderers = Arc::new(
        (1..=u64::from(renderers))
            .map(RendererId)
            .collect::<BTreeSet<_>>(),
    );
    frame
}

fn gamma_passes() -> ProgramShader {
    let source = no_cull(shader(
        &[],
        &[PassSpec {
            tags: Vec::new(),
            variants: vec![variant(&[], ALBEDO, "fs_shifted", albedo_parameters())],
        }],
    ));
    ProgramShader::new(source.shader, source.chunks).unwrap()
}

fn draw_plans(rig: &mut Rig, frame: &OffscreenFrame, expected_draws: usize) -> BuildMetrics {
    let metrics = BuildMetrics::default();
    let operations = rig
        .state
        .build_measured(&mut rig.runtime, &rig.arena, frame, Some(&metrics))
        .unwrap();
    assert_eq!(operations.planned_draws(), expected_draws);
    drop(operations);
    metrics
}

/// A frame whose immutable inputs did not change hashes no pipeline key again and reuses the
/// checked draw payloads it built before. The work counters prove it: a hash, a bind group or a
/// draw payload made anew would show up in each of them.
#[test]
fn unchanged_draw_inputs_reuse_their_pipeline_key_and_checked_draw() {
    let mut rig = Rig::new();
    let mut frame = fingerprint_fixture(&mut rig, 12);
    let cold = draw_plans(&mut rig, &frame, 12);
    // The 12 draws share one request: one program, one state and the same ordered bind-group
    // layouts, so the cold frame hashes its pipeline key once.
    assert_eq!(cold.pipeline_key_hashes.get(), 1);
    assert_eq!(rig.runtime.stats().bind_groups_built, 12);
    assert_eq!(rig.runtime.stats().draws_prepared, 12);
    move_view(&mut frame, 0);
    let before = rig.runtime.stats();
    let warm = draw_plans(&mut rig, &frame, 12);
    let after = rig.runtime.stats();
    assert_eq!(warm.pipeline_key_hashes.get(), 0);
    assert_eq!(after.bind_groups_built, before.bind_groups_built);
    assert_eq!(after.draws_prepared, before.draws_prepared);
    assert_eq!(
        after.offscreen_draw_hits - before.offscreen_draw_hits,
        12,
        "every draw reused its checked payload"
    );
}

/// A render-state input change re-keys exactly the draws whose state changed; a renderer whose
/// inputs did not change is not re-hashed.
#[test]
fn each_changed_pipeline_input_keys_its_own_draws() {
    let mut rig = Rig::new();
    let mut frame = fingerprint_fixture(&mut rig, 4);
    move_view(&mut frame, 0);
    assert_eq!(draw_plans(&mut rig, &frame, 4).pipeline_key_hashes.get(), 1);
    frame.cameras.get_mut(&CAMERA).unwrap().front_face = wgpu::FrontFace::Ccw;
    // The state change re-keys the frame's one request: it stands for the request's inputs,
    // not for each draw, so the change hashes once for all four draws.
    assert_eq!(draw_plans(&mut rig, &frame, 4).pipeline_key_hashes.get(), 1);
    // Another renderer of an unchanged material joins, sharing its material's already keyed
    // request, so nothing is hashed again.
    let mut item = renderer(1, LEFT, [0.5, 1.0, 0.0, 0.0]);
    item.mesh = MeshId(1);
    frame.renderers.insert(RendererId(5), item);
    frame.cameras.get_mut(&CAMERA).unwrap().renderers =
        Arc::new((1..=5).map(RendererId).collect::<BTreeSet<_>>());
    assert_eq!(draw_plans(&mut rig, &frame, 5).pipeline_key_hashes.get(), 0);
}

const SHARED_GLOBAL: &str = "
struct Global { tint: vec4<f32> }
@group(0) @binding(0) var<uniform> settings: Global;
@vertex fn vs_main(@location(0) position: vec3<f32>) -> @builtin(position) vec4<f32> {
    return vec4<f32>(position, 1.0);
}
@fragment fn fs_main() -> @location(0) vec4<f32> { return settings.tint; }
";

#[test]
fn shared_packed_blocks_are_hashed_and_placed_once_per_build() {
    use worldrunner_unity_serialized::shader_parameters::VariantParameters;

    let mut rig = Rig::new();
    let mut frame = halves(&mut rig, 1 << LEFT);
    let name = "PGlobalsShared";
    let parameters = VariantParameters {
        constant_buffers: vec![constant_buffer(name, 16, vec![vector_member("_Time", 0)])],
        bindings: vec![binding(
            name,
            slot(0, 0, FRAGMENT),
            ResourceKind::ConstantBuffer,
        )],
    };
    let source = no_cull(shader(
        &[],
        &[PassSpec {
            tags: Vec::new(),
            variants: vec![variant(&[], SHARED_GLOBAL, "fs_main", parameters)],
        }],
    ));
    rig.state.add_shader(
        SHADER,
        ProgramShader::new(source.shader, source.chunks).unwrap(),
    );
    frame.cameras.get_mut(&CAMERA).unwrap().pass = PassSelector::Index(0);
    frame.renderers.remove(&RendererId(2));
    for id in 2..=32 {
        frame
            .renderers
            .insert(RendererId(id), frame.renderers[&RendererId(1)].clone());
    }
    for tick in 0..2 {
        move_view(&mut frame, tick);
        let metrics = BuildMetrics::default();
        let operations = rig
            .state
            .build_measured(&mut rig.runtime, &rig.arena, &frame, Some(&metrics))
            .unwrap();
        assert_eq!(operations.planned_draws(), 32);
        assert_eq!(metrics.uniform_blocks_packed.get(), 1);
        assert_eq!(operations.constants_use().shared, 31);
        assert_eq!(metrics.constant_placements.get(), 1);
        assert_eq!(metrics.constant_hashes.get(), 1);
    }
}

#[test]
fn a_reused_packed_block_is_not_hashed_again() {
    use worldrunner_unity_serialized::shader_parameters::VariantParameters;

    let mut rig = Rig::new();
    let mut frame = halves(&mut rig, 1 << LEFT);
    let name = "PGlobalsReused";
    let parameters = VariantParameters {
        constant_buffers: vec![constant_buffer(name, 16, vec![vector_member("_Time", 0)])],
        bindings: vec![binding(
            name,
            slot(0, 0, FRAGMENT),
            ResourceKind::ConstantBuffer,
        )],
    };
    let source = no_cull(shader(
        &[],
        &[PassSpec {
            tags: Vec::new(),
            variants: vec![variant(&[], SHARED_GLOBAL, "fs_main", parameters)],
        }],
    ));
    rig.state.add_shader(
        SHADER,
        ProgramShader::new(source.shader, source.chunks).unwrap(),
    );
    frame.cameras.get_mut(&CAMERA).unwrap().pass = PassSelector::Index(0);
    move_view(&mut frame, 0);
    // The first build packs and hashes the block. Later builds of the same values reuse the
    // packed block, whose bytes and hash are as they were.
    for (tick, hashes) in [(0, 1), (1, 0), (2, 0)] {
        let metrics = BuildMetrics::default();
        let operations = rig
            .state
            .build_measured(&mut rig.runtime, &rig.arena, &frame, Some(&metrics))
            .unwrap();
        assert!(operations.planned_draws() > 0);
        assert_eq!(metrics.constant_placements.get(), 1, "build {tick}");
        assert_eq!(metrics.constant_hashes.get(), hashes, "build {tick}");
    }
}

#[test]
fn moved_view_warm_draws_emit_the_same_rgba_as_fresh_draws() {
    let mut retained = Rig::new();
    let mut frame = fixture(&mut retained);
    let read = [(super::camera::TARGET, 0, 0)];
    move_view(&mut frame, 0);
    let before = retained.run(&frame, &read).unwrap();
    // A large tick displacement keeps the shader's 0.0001 multiplier visible in RGBA8.
    move_view(&mut frame, 1024);
    let after = retained.run(&frame, &read).unwrap();
    let mut fresh = Rig::new();
    let mut fresh_frame = fixture(&mut fresh);
    move_view(&mut fresh_frame, 1024);
    let reference = fresh.run(&fresh_frame, &read).unwrap();
    assert_ne!(
        before, reference,
        "the moved view must change the reference image"
    );
    assert_eq!(after, reference, "warm draws lost the changed globals");
}

#[test]
fn camera_and_clock_each_invalidate_warm_draw_constants() {
    let read = [(super::camera::TARGET, 0, 0)];
    let mut retained = Rig::new();
    let mut frame = fixture(&mut retained);
    move_view(&mut frame, 0);
    let mut previous = retained.run(&frame, &read).unwrap();
    for (clock, eye) in [(0.0, 1024.0), (2048.0, 1024.0), (2048.0, 0.0), (0.0, 0.0)] {
        let mut fresh = Rig::new();
        let mut reference = fixture(&mut fresh);
        for current in [&mut reference, &mut frame] {
            Arc::make_mut(&mut current.globals)
                .values
                .values
                .set("_Time", PropertyValue::Vector([clock; 4]));
            current.cameras.get_mut(&CAMERA).unwrap().values.values.set(
                "_WorldSpaceCameraPos",
                PropertyValue::Vector([eye, eye + 1.0, eye + 2.0, 1.0]),
            );
        }
        let expected = fresh.run(&reference, &read).unwrap();
        assert_eq!(expected.len(), 1);
        assert_eq!(expected[0].len(), 8 * 8 * 4);
        assert_ne!(
            expected, previous,
            "input change invisible: clock={clock} eye={eye}"
        );
        let actual = retained.run(&frame, &read).unwrap();
        assert_eq!(actual, expected, "stale input: clock={clock} eye={eye}");
        previous = expected;
    }
}

/// What one build of a fixture's draws did at the shared semantic operations of the apply path:
/// sampler-state resolutions merged from per-texture read descriptions, and full binding-plan
/// applications. The counters sit at the semantic operation itself, so a retained replay that
/// repeats either shows up here whatever helper it runs through.
#[derive(Clone, Copy, Debug)]
struct SamplerWork {
    merged: usize,
    applied: usize,
}

fn sampler_work(rig: &mut Rig, frame: &OffscreenFrame, draws: usize) -> SamplerWork {
    let metrics = BuildMetrics::default();
    let operations = rig
        .state
        .build_measured(&mut rig.runtime, &rig.arena, frame, Some(&metrics))
        .unwrap();
    assert_eq!(operations.planned_draws(), draws);
    drop(operations);
    SamplerWork {
        merged: metrics.sampler_states_merged.get(),
        applied: metrics.draw_plans_applied.get(),
    }
}

fn select_material_for_draw_seven(frame: &mut OffscreenFrame, material: u64) {
    let renderer = frame.renderers.get_mut(&RendererId(7)).unwrap();
    Arc::make_mut(&mut renderer.materials)[0] = MaterialId(material);
}

fn fresh_sampler_reference(tick: u16, selected_material: u64) -> Vec<u8> {
    let mut fresh = Rig::new();
    let mut fresh_frame = fixture(&mut fresh);
    let mut updated = source(101, [1, 1], vec![200, 100, 50, 255]);
    updated.sampler = Some(SamplerState::new(
        Wrap::Repeat,
        Wrap::Repeat,
        Filter::Trilinear,
    ));
    fresh
        .state
        .set_texture(&mut fresh.runtime, &updated)
        .unwrap();
    select_material_for_draw_seven(&mut fresh_frame, selected_material);
    move_view(&mut fresh_frame, tick);
    fresh
        .run(&fresh_frame, &[(super::camera::TARGET, 0, 0)])
        .unwrap()
        .remove(0)
}

/// The first build resolves each draw's sampler state from its texture read. Retained plans
/// reuse that resolution across moving views until a texture or draw selection changes.
#[test]
fn warm_draws_reuse_sampler_resolutions_and_changing_inputs_resolve_fresh_ones() {
    let mut rig = Rig::new();
    let mut frame = fixture(&mut rig);
    move_view(&mut frame, 0);
    let cold = sampler_work(&mut rig, &frame, usize::from(DRAW_COUNT));
    assert_eq!(
        cold.merged,
        usize::from(DRAW_COUNT),
        "every draw merges its texture's sampler state on the first build"
    );
    assert_eq!(cold.applied, usize::from(DRAW_COUNT));

    // Moving the view changes constants while the texture, sampler state and selection stay
    // the same. The very next build can already replay the first build's applied plan.
    for tick in 1..=2 {
        move_view(&mut frame, tick);
        let warm = sampler_work(&mut rig, &frame, usize::from(DRAW_COUNT));
        assert_eq!(
            warm.merged, 0,
            "warm draws must reuse the retained sampler resolution at tick {tick}"
        );
        assert_eq!(warm.applied, 0, "warm draws at tick {tick}");
    }

    // A changed sampler state re-describes the reads: the next build resolves fresh equivalents
    // for exactly the draws whose textures changed.
    let changed = TextureId(101);
    let mut updated = source(changed.0, [1, 1], vec![200, 100, 50, 255]);
    updated.sampler = Some(SamplerState::new(
        Wrap::Repeat,
        Wrap::Repeat,
        Filter::Trilinear,
    ));
    rig.state.set_texture(&mut rig.runtime, &updated).unwrap();
    move_view(&mut frame, 3);
    let reworked = sampler_work(&mut rig, &frame, usize::from(DRAW_COUNT));
    assert_eq!(
        reworked.merged,
        usize::from(DRAW_COUNT) / usize::from(MATERIAL_COUNT),
        "exactly the draws reading the replaced texture resolve anew"
    );

    // With the changed description settled, a moved view resolves nothing again.
    move_view(&mut frame, 4);
    let warm = sampler_work(&mut rig, &frame, usize::from(DRAW_COUNT));
    assert_eq!(warm.merged, 0);
    assert_eq!(warm.applied, 0);

    // A changed selection (one renderer swaps to another material) re-resolves only that draw.
    // Every material has its own source texture, so the swapped draw describes a new read.
    select_material_for_draw_seven(&mut frame, 8);
    move_view(&mut frame, 5);
    let swapped = sampler_work(&mut rig, &frame, usize::from(DRAW_COUNT));
    assert_eq!(swapped.merged, 1, "only the swapped draw resolves anew");
    let selected = rig.run(&frame, &[(super::camera::TARGET, 0, 0)]).unwrap();
    assert_eq!(
        selected[0],
        fresh_sampler_reference(5, 8),
        "the changed selection and updated texture must match a fresh build"
    );

    // The selection is set back and the frame runs for pixels: the warm replay stays sound
    // across the selection change, none of its bindings stale.
    select_material_for_draw_seven(&mut frame, 7);
    move_view(&mut frame, 6);
    let read = [(super::camera::TARGET, 0, 0)];
    let settled = rig.run(&frame, &read).unwrap();
    assert_eq!(settled[0], fresh_sampler_reference(6, 7));
    let after = sampler_work(&mut rig, &frame, usize::from(DRAW_COUNT));
    assert_eq!(after.merged, 0);
    assert_eq!(after.applied, 0);

    // Removing a position channel skips only the affected camera draws. Restoring the mesh
    // must restore those draws and their pixels.
    let mut bare = quad(0.5);
    bare.channels.retain(|channel| {
        channel.source != worldrunner_render_program::unity::synthetic::shaders::POSITION
    });
    rig.state
        .set_mesh(&mut rig.runtime, MeshId(1), &bare)
        .unwrap();
    let omitted = rig.build(&frame).unwrap();
    assert_eq!(
        omitted.planned_draws(),
        usize::from(DRAW_COUNT) - usize::from(DRAW_COUNT) / usize::from(MESH_COUNT),
        "draws with a mesh missing the position channel are omitted"
    );
    assert_eq!(
        omitted.missing_channel_draws(),
        vec![MissingChannelDraws {
            channel: 0,
            input: 0,
            draws: usize::from(DRAW_COUNT) / usize::from(MESH_COUNT),
        }]
    );
    assert_eq!(
        omitted.camera_draws(),
        super::camera::drawn(
            usize::from(DRAW_COUNT) - usize::from(DRAW_COUNT) / usize::from(MESH_COUNT),
            0,
            0,
            usize::from(DRAW_COUNT) / usize::from(MESH_COUNT),
        )
    );
    drop(omitted);
    rig.state
        .set_mesh(&mut rig.runtime, MeshId(1), &quad(0.5))
        .unwrap();
    let rebuilt = sampler_work(&mut rig, &frame, usize::from(DRAW_COUNT));
    assert!(rebuilt.merged > 0, "restored draws resolve sampler state");
    let recovered = rig.run(&frame, &read).unwrap();
    assert_eq!(
        recovered[0],
        fresh_sampler_reference(6, 7),
        "the frame with restored draws must match a fresh build"
    );
}

#[test]
fn a_new_texture_between_cached_draws_changes_only_its_own_stripe() {
    use super::camera::render;
    use super::rig::pixel;

    let mut rig = Rig::new();
    let mut frame = fingerprint_fixture(&mut rig, 4);
    for (id, center) in [(1, -0.75), (2, -0.25), (3, 0.25), (4, 0.75)] {
        let item = renderer(id, LEFT, [0.25, 1.0, center, 0.0]);
        frame.renderers.insert(RendererId(id), item);
        let mut stripe = material([1.0; 4], 2000);
        stripe.properties.textures.insert(
            "_Albedo".to_owned(),
            TextureInput {
                texture: TextureId(100 + id),
                sampler: None,
            },
        );
        frame.materials.insert(MaterialId(id), stripe);
    }
    let original = render(&mut rig, &frame);
    let second = frame.materials.get_mut(&MaterialId(2)).unwrap();
    second
        .properties
        .textures
        .get_mut("_Albedo")
        .unwrap()
        .texture = TextureId(150);
    for misses in [1, 0] {
        let before = rig.runtime.stats();
        let changed = render(&mut rig, &frame);
        for y in 0..8 {
            for x in 0..8 {
                let old = [1, 2, 3, 4][x as usize / 2];
                let new = [1, 50, 3, 4][x as usize / 2];
                assert_eq!(pixel(&original, 8, (x, y)), [old, 255, 127, 255]);
                assert_eq!(pixel(&changed, 8, (x, y)), [new, 255, 127, 255]);
            }
        }
        let after = rig.runtime.stats();
        assert_eq!(rig.finish_builds(before), (misses, misses));
        assert_eq!(
            after.offscreen_draw_hits - before.offscreen_draw_hits,
            4 - misses
        );
        assert_eq!(
            after.offscreen_group_hits - before.offscreen_group_hits,
            4 - misses
        );
    }
}

/// A steady camera pass builds no owned pipeline shape and clones no draw geometry per draw: the
/// counts of both stay at zero however many draws the pass holds, and a cold frame builds a shape
/// only for the request it keys and a geometry only for each draw it prepares.
#[test]
fn a_steady_camera_pass_builds_no_shapes_or_geometry_clones_whatever_its_draw_count() {
    for draws in [4_u16, 12, 40] {
        let mut rig = Rig::new();
        let mut frame = fingerprint_fixture(&mut rig, draws);
        let cold = draw_plans(&mut rig, &frame, usize::from(draws));
        assert_eq!(cold.pipeline_shapes_built.get(), 1, "cold {draws}");
        assert_eq!(
            cold.draw_geometry_clones.get(),
            usize::from(draws),
            "cold {draws}"
        );
        for tick in 0..3 {
            move_view(&mut frame, tick);
            let before = rig.runtime.stats();
            let warm = draw_plans(&mut rig, &frame, usize::from(draws));
            let after = rig.runtime.stats();
            if tick > 0 {
                assert_eq!(after.draws_prepared, before.draws_prepared, "{draws}");
                assert_eq!(warm.pipeline_shapes_built.get(), 0, "{draws} shapes");
                assert_eq!(warm.draw_geometry_clones.get(), 0, "{draws} clones");
            }
        }
    }
}
