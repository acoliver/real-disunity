//! Counts-only warm planning characterization used for the chunk 9 release measurement.

use std::collections::BTreeSet;
use std::sync::Arc;

use worldrunner_render_program::ids::{MaterialId, MeshId, RendererId};
use worldrunner_render_program::runtime::RuntimeStats;
use worldrunner_render_program::unity::offscreen::BuildMetrics;
use worldrunner_render_program::unity::offscreen::frame::OffscreenFrame;

use super::camera::SHADER;
use super::camera::{CAMERA, LEFT, halves, material, renderer};
use super::rig::source;
use super::rig::{QUAD, Rig, quad};
use worldrunner_render_program::ids::TextureId;
use worldrunner_render_program::layers::TextureInput;
use worldrunner_render_program::properties::PropertyValue;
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
    let mut registrations = 0;
    let mut views = 0;
    for tick in 0..builds {
        move_view(&mut frame, tick + 2);
        let before = rig.runtime.stats();
        let metrics = measured(&mut rig, &frame);
        assert_eq!(work(&rig, before)[0..3], [0, u64::from(DRAW_COUNT), 0]);
        assert_eq!(metrics.draw_plans_applied.get(), usize::from(DRAW_COUNT));
        assert_eq!(metrics.uniform_blocks_packed.get(), 1);
        registrations += metrics.geometry_registrations.get();
        views += metrics.geometry_view_requests.get();
        exclusive.push(
            metrics
                .plan
                .get()
                .checked_sub(metrics.pack_constants.get())
                .unwrap(),
        );
    }
    exclusive.sort_unstable();
    let mid = exclusive.len() / 2;
    let median = (exclusive[mid] + exclusive[(exclusive.len() - 1) / 2]) / 2;
    eprintln!(
        "warm_plan_cost: builds={builds} draws={DRAW_COUNT} materials={MATERIAL_COUNT} meshes={MESH_COUNT} exclusive_plan={:.3} us/draw geometry_registrations={registrations} geometry_view_requests={views}",
        median.as_secs_f64() * 1e6 / f64::from(DRAW_COUNT)
    );
    assert!(registrations <= usize::from(builds) * usize::from(MESH_COUNT));
    assert!(views <= usize::from(builds) * usize::from(3 * MESH_COUNT));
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
