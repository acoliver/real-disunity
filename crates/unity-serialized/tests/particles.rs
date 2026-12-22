#[path = "support/decode.rs"]
mod decode;
mod support;

use decode::decode_one;
use support::writer::{
    BurstSpec, CurveSpec, GradientSpec, Key, byte_list, bursts, gradient, minmax_curve,
    minmax_gradient, refs, renderer_base,
};
use worldrunner_unity_serialized::{
    ClassId, SerializedError,
    graphics::{Renderer, RendererSettings},
    object::{ObjectReader, PPtr},
    particles::{
        AnimationCurve, Burst, ColorBySpeedModule, ColorOverLifetimeModule,
        CollisionModule, EmissionModule, ExternalForcesModule, ForceOverLifetimeModule,
        Gradient, InheritVelocityModule, InitialModule, Keyframe, LimitVelocityModule,
        MinMaxCurve, MinMaxGradient, NoiseModule, ParticleSystem, ParticleSystemRenderer,
        RotationBySpeedModule, RotationOverLifetimeModule, ShapeModule, SizeOverLifetimeModule,
        SubEmittersModule, TextureSheetModule, TrailsModule, VelocityOverLifetimeModule,
    },
    write::ObjectWriter,
};

const fn ptr(path_id: i64) -> PPtr {
    PPtr {
        file_id: 0,
        path_id,
    }
}

fn key(time: f32, value: f32, in_slope: f32, out_slope: f32, weighted_mode: i32, in_weight: f32, out_weight: f32) -> Key {
    Key {
        time,
        value,
        in_slope,
        out_slope,
        weighted_mode,
        in_weight,
        out_weight,
    }
}

fn decoded_key(k: Key) -> Keyframe {
    Keyframe {
        time: k.time,
        value: k.value,
        in_slope: k.in_slope,
        out_slope: k.out_slope,
        weighted_mode: k.weighted_mode,
        in_weight: k.in_weight,
        out_weight: k.out_weight,
    }
}

fn decoded_curve(keys: &[Key]) -> AnimationCurve {
    AnimationCurve {
        keys: keys.iter().copied().map(decoded_key).collect(),
        pre_infinity: 2,
        post_infinity: 2,
        rotation_order: 4,
    }
}

fn decoded_minmax(spec: &CurveSpec) -> MinMaxCurve {
    MinMaxCurve {
        mode: spec.mode,
        scalar_max: spec.scalar_max,
        scalar_min: spec.scalar_min,
        max_curve: decoded_curve(&spec.max_keys),
        min_curve: decoded_curve(&spec.min_keys),
    }
}

fn decoded_gradient(spec: &GradientSpec) -> Gradient {
    Gradient {
        colors: spec.colors,
        color_times: spec.color_times,
        alpha_times: spec.alpha_times,
        mode: spec.mode,
        color_space: spec.color_space,
        color_key_count: spec.color_key_count,
        alpha_key_count: spec.alpha_key_count,
    }
}

fn decoded_minmax_gradient(
    mode: i32,
    max_color: [f32; 4],
    min_color: [f32; 4],
    max_gradient: &GradientSpec,
    min_gradient: &GradientSpec,
) -> MinMaxGradient {
    MinMaxGradient {
        mode,
        max_color,
        min_color,
        max_gradient: decoded_gradient(max_gradient),
        min_gradient: decoded_gradient(min_gradient),
    }
}

/// A constant curve with `scalar_max` and `scalar_min`.
fn c(scalar_max: f32, scalar_min: f32) -> CurveSpec {
    CurveSpec::constant(scalar_max, scalar_min)
}

fn const_curve(scalar_max: f32, scalar_min: f32) -> MinMaxCurve {
    decoded_minmax(&c(scalar_max, scalar_min))
}

/// The gradient every white gradient below writes.
fn white() -> GradientSpec {
    GradientSpec::white()
}

fn white_gradient() -> MinMaxGradient {
    decoded_minmax_gradient(0, [1.0; 4], [1.0; 4], &white(), &white())
}

/// The byte lists a renderer test writes after the scalar fields.
struct RendererTail {
    streams: Vec<Vec<u8>>,
    between: u32,
    second: Vec<Vec<u8>>,
    meshes: Vec<PPtr>,
    weights: [f32; 4],
}

fn renderer_bytes(big_endian: bool, materials: &[PPtr], tail: &RendererTail) -> Vec<u8> {
    let mut w = ObjectWriter::new(big_endian);
    renderer_base(&mut w, materials);
    w.u8(0).bytes(&[0, 0]).u8(0).align();
    w.f32(0.0).f32(0.5).f32(0.0).f32(0.0).f32(0.0).f32(0.0).f32(1.0).f32(0.0);
    w.i32(0);
    w.floats(&[0.0, 0.0, 0.0]).floats(&[0.0, 0.0, 0.0]);
    w.u32(0).f32(1.0).f32(0.0);
    byte_list(&mut w, &tail.streams.concat());
    w.u32(tail.between);
    byte_list(&mut w, &tail.second.concat());
    for mesh in &tail.meshes {
        w.pptr(*mesh);
    }
    w.floats(&tail.weights);
    w.finish()
}

fn expected_renderer_base(materials: Vec<PPtr>) -> Renderer {
    Renderer {
        game_object: ptr(8),
        enabled: true,
        settings: RendererSettings {
            cast_shadows: 1,
            receive_shadows: 2,
            dynamic_occludee: 3,
            static_shadow_caster: 4,
            motion_vectors: 5,
            light_probe_usage: 6,
            reflection_probe_usage: 7,
            ray_tracing_mode: 8,
            ray_trace_procedural: 9,
            ray_tracing_build_flags_override: 10,
            ray_tracing_build_flags: 11,
            small_mesh_culling: 12,
        },
        force_mesh_lod: -1,
        mesh_lod_selection_bias: 0.25,
        rendering_layer_mask: u32::MAX,
        renderer_priority: -3,
        lightmap_index: 65_535,
        lightmap_index_dynamic: 7,
        lightmap_tiling_offset: [1.0, 1.0, 0.0, 0.0],
        lightmap_tiling_offset_dynamic: [2.0, 2.0, 0.5, 0.5],
        materials,
        static_batch: [1, 2],
        static_batch_root: ptr(11),
        probe_anchor: ptr(12),
        light_probe_volume_override: ptr(13),
        sorting_layer_id: 9,
        sorting_layer: -2,
        sorting_order: 5,
        mask_interaction: 1,
    }
}

#[test]
fn decodes_renderer_with_one_material() {
    let tail = RendererTail {
        streams: vec![vec![1, 2, 3, 4, 5]],
        between: 7,
        second: vec![vec![9, 8, 7, 6]],
        meshes: vec![ptr(0); 4],
        weights: [1.0, 0.0, 0.0, 0.0],
    };
    let bytes = renderer_bytes(false, &[ptr(42)], &tail);
    let decoded: ParticleSystemRenderer =
        decode_one(ClassId::PARTICLE_SYSTEM_RENDERER, bytes, false).unwrap();
    assert_eq!(decoded.renderer, expected_renderer_base(vec![ptr(42)]));
    assert_eq!(decoded.vertex_streams, tail.streams.concat());
    assert_eq!(decoded.unknown_between_streams, 7);
    assert_eq!(decoded.second_vertex_streams, tail.second.concat());
    assert_eq!(decoded.meshes, tail.meshes);
    assert_eq!(decoded.mesh_weights, tail.weights);
}

#[test]
fn decodes_renderer_with_several_materials_and_stream_lengths() {
    let tail = RendererTail {
        streams: vec![vec![], vec![1, 2, 3, 4, 5], vec![6, 7, 8, 9, 10, 11, 12]],
        between: 0,
        second: vec![vec![2, 4, 6, 8]],
        meshes: vec![ptr(31), ptr(0), ptr(0), ptr(0)],
        weights: [0.5, 0.25, 0.25, 0.0],
    };
    let materials = [ptr(1), ptr(2), ptr(3)];
    let bytes = renderer_bytes(true, &materials, &tail);
    let decoded: ParticleSystemRenderer =
        decode_one(ClassId::PARTICLE_SYSTEM_RENDERER, bytes, true).unwrap();
    assert_eq!(
        decoded.renderer,
        expected_renderer_base(materials.to_vec())
    );
    assert_eq!(decoded.vertex_streams, tail.streams.concat());
    assert_eq!(decoded.second_vertex_streams, tail.second.concat());
    assert_eq!(decoded.meshes, tail.meshes);
    assert_eq!(decoded.mesh_weights, tail.weights);
}

#[test]
fn decodes_a_minmax_curve_of_each_mode() {
    for mode in [0, 1, 2, 3] {
        let spec = CurveSpec::curved(
            mode,
            9.0,
            -9.0,
            vec![key(0.0, 1.0, 0.1, 0.2, 0, 0.3, 0.4)],
            vec![key(0.5, 2.0, 0.5, 0.6, 1, 0.7, 0.8)],
        );
        let mut w = ObjectWriter::new(false);
        minmax_curve(&mut w, &spec);
        // Sentinel: a second curve right after, to catch a misread length.
        minmax_curve(&mut w, &c(5.0, 6.0));
        let bytes = w.finish();
        let mut reader = worldrunner_unity_serialized::object::ObjectReader::new(&bytes, false);
        let decoded = MinMaxCurve::read(&mut reader).unwrap();
        assert_eq!(decoded, decoded_minmax(&spec), "mode {mode}");
    }
}

#[test]
fn decodes_a_gradient_of_each_mode() {
    for mode in [0, 1, 2] {
        let mut spec = white();
        spec.mode = mode;
        let mut w = ObjectWriter::new(false);
        gradient(&mut w, &spec);
        let bytes = w.finish();
        let mut reader = worldrunner_unity_serialized::object::ObjectReader::new(&bytes, false);
        assert_eq!(Gradient::read(&mut reader).unwrap(), decoded_gradient(&spec), "mode {mode}");
    }
}

#[test]
fn rejects_an_unknown_curve_mode() {
    let mut w = ObjectWriter::new(false);
    minmax_curve(&mut w, &CurveSpec::curved(4, 1.0, 0.0, Vec::new(), Vec::new()));
    let bytes = w.finish();
    let mut reader = worldrunner_unity_serialized::object::ObjectReader::new(&bytes, false);
    assert!(matches!(
        MinMaxCurve::read(&mut reader),
        Err(SerializedError::InvalidEnum { .. })
    ));
}

#[test]
fn rejects_an_unknown_gradient_mode() {
    let mut spec = white();
    spec.mode = 3;
    let mut w = ObjectWriter::new(false);
    gradient(&mut w, &spec);
    let bytes = w.finish();
    let mut reader = worldrunner_unity_serialized::object::ObjectReader::new(&bytes, false);
    assert!(matches!(
        Gradient::read(&mut reader),
        Err(SerializedError::InvalidEnum { .. })
    ));
}

#[test]
fn curves_of_different_lengths_do_not_shift_later_fields() {
    let long = CurveSpec::curved(
        1,
        3.0,
        4.0,
        vec![
            key(0.0, 0.0, 0.0, 1.0, 0, 1.0, 1.0),
            key(0.5, 0.5, 1.0, 1.0, 0, 1.0, 1.0),
            key(1.0, 1.0, 1.0, 0.0, 0, 1.0, 1.0),
        ],
        vec![key(0.0, 0.25, 0.0, 0.0, 0, 0.0, 0.0)],
    );
    let mut w = ObjectWriter::new(false);
    minmax_curve(&mut w, &long);
    w.i32(77);
    let bytes = w.finish();
    let mut reader = worldrunner_unity_serialized::object::ObjectReader::new(&bytes, false);
    assert_eq!(MinMaxCurve::read(&mut reader).unwrap(), decoded_minmax(&long));
    assert_eq!(reader.i32().unwrap(), 77);
}


// ---------------------------------------------------------------------------
// System builder: writes every field in order with distinct values.
// ---------------------------------------------------------------------------

/// A fully populated system, used by the main decode test and the truncation test.
struct SystemSpec {
    bursts: Vec<BurstSpec>,
    first_refs: Vec<PPtr>,
    second_refs: Vec<PPtr>,
}

fn system_spec(bursts: Vec<BurstSpec>, first_refs: Vec<PPtr>, second_refs: Vec<PPtr>) -> SystemSpec {
    SystemSpec { bursts, first_refs, second_refs }
}

fn write_initial(w: &mut ObjectWriter) {
    w.u8(1).align();
    minmax_curve(w, &c(5.0, 2.0));
    minmax_curve(w, &c(0.0, 1.0));
    minmax_gradient(w, 0, [1.0; 4], [1.0, 0.663, 0.525, 0.227], &white(), &white());
    minmax_curve(w, &c(7.0, 6.0));
    minmax_curve(w, &c(1.0, 1.0));
    minmax_curve(w, &c(1.0, 1.0));
    minmax_curve(w, &c(0.0698, 0.0));
    minmax_curve(w, &c(1.5708, 0.0));
    minmax_curve(w, &c(0.0, 1.5708));
    w.f32(0.0).i32(0).i32(700);
    w.i32(0).i32(0).i32(0);
    w.u8(0).u8(0).align();
    minmax_curve(w, &c(0.0, 0.0));
}

fn write_shape(w: &mut ObjectWriter) {
    w.i32(1).i32(5).f32(8.43).f32(5.0);
    w.floats(&[0.0, 0.0, 0.0]).f32(1.0).f32(0.2);
    w.floats(&[0.0, 0.0, 0.0]);
    w.floats(&[0.0, 0.0, 0.0]);
    w.floats(&[2.0, 0.0, 0.0]);
    for _ in 0..5 { w.i32(0); }
    minmax_curve(w, &c(1.0, 1.0));
    for _ in 0..22 { w.i32(0); }
    w.i32(257).f32(0.0).f32(0.0).f32(2.25);
    w.f32(1.0);
    w.i32(0).i32(0);
    minmax_curve(w, &c(1.0, 1.0));
    w.f32(360.0);
    w.i32(0).i32(0);
    minmax_curve(w, &c(1.0, 1.0));
}

fn write_emission(w: &mut ObjectWriter, bursts: &[BurstSpec]) {
    w.i32(1);
    minmax_curve(w, &c(55.0, 10.0));
    minmax_curve(w, &c(0.0, 0.0));
    w.i32(0);
    write_bursts(w, bursts);
}

fn write_bursts(w: &mut ObjectWriter, list: &[BurstSpec]) {
    bursts(w, list);
}

fn write_size(w: &mut ObjectWriter) {
    w.i32(1);
    minmax_curve(w, &CurveSpec::curved(
        1, 1.0, 1.0,
        vec![key(0.0, 1.0, 0.0, 0.0, 0, 0.0, 0.0), key(1.0, 0.0, -2.0, -2.0, 0, 0.0, 0.0)],
        vec![key(0.0, 0.0, 0.0, 1.0, 0, 0.0, 0.0), key(1.0, 1.0, 1.0, 0.0, 0, 0.0, 0.0)],
    ));
    minmax_curve(w, &CurveSpec::curved(1, 1.0, 1.0,
        vec![key(0.0, 0.0, 0.0, 1.0, 0, 0.0, 0.0), key(1.0, 1.0, 1.0, 0.0, 0, 0.0, 0.0)], Vec::new()));
    minmax_curve(w, &CurveSpec::curved(1, 1.0, 1.0,
        vec![key(0.0, 0.0, 0.0, 1.0, 0, 0.0, 0.0), key(1.0, 1.0, 1.0, 0.0, 0, 0.0, 0.0)], Vec::new()));
    w.u8(0).align();
}

fn write_rotation(w: &mut ObjectWriter) {
    w.i32(0);
    minmax_curve(w, &c(0.0, 0.0));
    minmax_curve(w, &c(0.0, 0.0));
    minmax_curve(w, &c(0.7854, 0.7854));
    w.u8(0).align();
}

fn write_color_over_lifetime(w: &mut ObjectWriter) {
    w.i32(1);
    let mut max_g = white();
    max_g.colors[0] = [0.997, 1.0, 0.816, 0.0];
    max_g.colors[1] = [1.0, 0.861, 0.684, 0.0];
    let mut min_g = white();
    min_g.colors[0] = [0.997, 1.0, 0.816, 0.0];
    min_g.colors[1] = [1.0, 0.861, 0.684, 0.0];
    minmax_gradient(w, 1, [1.0; 4], [1.0; 4], &max_g, &min_g);
}

fn write_texture_sheet(w: &mut ObjectWriter) {
    w.i32(0).i32(0).i32(0).f32(30.0);
    minmax_curve(w, &CurveSpec::curved(1, 0.9999, 0.9999,
        vec![key(0.0, 0.0, 0.0, 1.0, 0, 0.0, 0.0), key(1.0, 1.0, 1.0, 0.0, 0, 0.0, 0.0)], Vec::new()));
    minmax_curve(w, &c(0.0, 0.0));
    w.i32(0).f32(1.0).i32(1).i32(1).i32(0).i32(0).f32(1.0);
    for _ in 0..8 { w.i32(0); }
}

fn write_velocity(w: &mut ObjectWriter) {
    w.i32(1);
    minmax_curve(w, &CurveSpec::curved(3, 30.0, -30.0, Vec::new(), Vec::new()));
    minmax_curve(w, &CurveSpec::curved(3, 8.0, -8.0, Vec::new(), Vec::new()));
    minmax_curve(w, &c(0.0, 0.0));
    for _ in 0..6 { minmax_curve(w, &c(0.0, 0.0)); }
    minmax_curve(w, &c(0.0, 0.0));
    minmax_curve(w, &c(0.1, 1.0));
    w.u8(0).align();
}

fn write_inherit_velocity(w: &mut ObjectWriter) {
    w.i32(0).i32(0);
    minmax_curve(w, &c(0.0, 0.0));
    w.i32(0);
    minmax_curve(w, &c(0.0, 1.0));
    w.f32(3.0).f32(2.0);
}

fn write_force(w: &mut ObjectWriter) {
    w.i32(0);
    minmax_curve(w, &c(55.0, 0.0));
    minmax_curve(w, &c(0.0, 0.0));
    minmax_curve(w, &c(0.0, 0.0));
    w.u8(0).align();
}

fn write_external_forces(w: &mut ObjectWriter) {
    w.i32(0);
    minmax_curve(w, &c(66.0, 1.0));
    w.i32(0).i32(-1).i32(0);
}

fn write_limit_velocity(w: &mut ObjectWriter) {
    w.i32(0);
    for _ in 0..4 { minmax_curve(w, &c(1.0, 1.0)); }
    w.i32(1).f32(0.0);
    minmax_curve(w, &c(36.7, 0.0));
}

fn write_noise(w: &mut ObjectWriter) {
    w.i32(1);
    minmax_curve(w, &c(0.04, 1.0));
    minmax_curve(w, &c(1.0, 1.0));
    minmax_curve(w, &c(1.0, 1.0));
    w.u8(0).align();
    w.f32(0.7).f32(0.0).i32(2).f32(0.5).f32(1.0).i32(2);
    minmax_curve(w, &c(-0.04, 0.0));
    for _ in 0..3 {
        minmax_curve(w, &CurveSpec::curved(1, 1.0, 1.0,
            vec![key(0.0, -1.0, 0.0, 2.0, 0, 0.0, 0.0), key(1.0, 1.0, 2.0, 0.0, 0, 0.0, 0.0)], Vec::new()));
    }
    w.i32(0);
    minmax_curve(w, &c(1.0, 1.0));
    minmax_curve(w, &c(0.0, 0.0));
    minmax_curve(w, &c(0.0, 0.0));
    w.i32(0);
    minmax_curve(w, &CurveSpec::curved(3, 0.2, 1.0, Vec::new(), Vec::new()));
    minmax_curve(w, &CurveSpec::curved(3, 0.1, 4.0, Vec::new(), Vec::new()));
    minmax_curve(w, &CurveSpec::curved(3, 0.1, 4.0, Vec::new(), Vec::new()));
    w.i32(0).f32(1.0).i32(0);
}

fn write_rotation_by_speed(w: &mut ObjectWriter) {
    w.i32(0);
    minmax_curve(w, &c(0.0, 0.0));
    minmax_curve(w, &c(0.0, 0.0));
    minmax_curve(w, &c(0.7854, 0.7854));
    w.i32(0).i32(0).f32(1.0);
}

fn write_color_by_speed(w: &mut ObjectWriter) {
    w.i32(0);
    minmax_gradient(w, 1, [1.0; 4], [1.0; 4], &white(), &white());
}

fn write_collision(w: &mut ObjectWriter, first_refs: &[PPtr], second_refs: &[PPtr]) {
    w.i32(0).f32(1.0);
    w.i32(0).i32(0).i32(0).i32(65_536);
    w.i32(0);
    refs(w, first_refs);
    minmax_curve(w, &c(0.0, 0.0));
    minmax_curve(w, &c(1.0, 1.0));
    minmax_curve(w, &c(0.0, 0.0));
    w.f32(0.0).f32(10_000.0).f32(1.0).i32(-1).i32(256).i32(0).f32(0.5);
    for _ in 0..7 { w.i32(0); }
    w.f32(1.0);
    refs(w, second_refs);
}

fn write_sub_emitters(w: &mut ObjectWriter) {
    for _ in 0..5 { w.i32(0); }
    w.i32(0).i32(0).f32(1.0).i32(0).f32(0.0).i32(0).i32(0).i32(0).i32(0x01010101);
    minmax_curve(w, &c(1.0, 1.0));
    minmax_curve(w, &c(1.0, 1.0));
    w.i32(20);
}

fn write_trails(w: &mut ObjectWriter) {
    w.i32(0).i32(0).f32(1.0);
    minmax_curve(w, &c(1.0, 1.0));
    w.f32(0.2).i32(0);
    w.f32(1.0).f32(1.0).i32(1).f32(0.5).i32(65_792).i32(1);
    minmax_gradient(w, 0, [1.0; 4], [1.0; 4], &white(), &white());
    minmax_curve(w, &c(1.0, 1.0));
    minmax_gradient(w, 0, [1.0; 4], [1.0; 4], &white(), &white());
    w.i32(0).i32(0).i32(4);
    minmax_gradient(w, 0, [1.0; 4], [1.0; 4], &white(), &white());
    for _ in 0..4 { minmax_curve(w, &c(0.0, 0.0)); }
    w.i32(0).i32(4);
    minmax_gradient(w, 0, [1.0; 4], [1.0; 4], &white(), &white());
    for _ in 0..4 { minmax_curve(w, &c(0.0, 0.0)); }
}

fn system_bytes(spec: &SystemSpec) -> Vec<u8> {
    let mut w = ObjectWriter::new(false);
    w.pptr(ptr(19086));
    w.f32(2.5).f32(0.75);
    w.i32(0).i32(0).i32(0).f32(0.0).f32(1.0).i32(0);
    w.u8(1).u8(1).u8(1).u8(0).align();
    w.i32(1);
    minmax_curve(&mut w, &c(0.0, 0.0));
    w.i32(1);
    w.pptr(ptr(0));
    w.i32(0).i32(0);
    write_initial(&mut w);
    write_shape(&mut w);
    write_emission(&mut w, &spec.bursts);
    write_size(&mut w);
    write_rotation(&mut w);
    write_color_over_lifetime(&mut w);
    write_texture_sheet(&mut w);
    write_velocity(&mut w);
    write_inherit_velocity(&mut w);
    write_force(&mut w);
    write_external_forces(&mut w);
    write_limit_velocity(&mut w);
    write_noise(&mut w);
    write_rotation_by_speed(&mut w);
    write_color_by_speed(&mut w);
    write_collision(&mut w, &spec.first_refs, &spec.second_refs);
    write_sub_emitters(&mut w);
    write_trails(&mut w);
    w.finish()
}

fn expected_system(spec: &SystemSpec) -> ParticleSystem {
    ParticleSystem {
        game_object: ptr(19086),
        duration: 2.5,
        simulation_speed: 0.75,
        enabled: true,
        stop_action: 0,
        culling_mode: 0,
        ring_buffer_mode: 0,
        ring_buffer_range: 0.0,
        unknown_36: 1.0,
        emitter_velocity_mode: 0,
        loop_flag: true,
        prewarm: true,
        play_on_awake: true,
        use_unscaled_time: false,
        auto_random_seed: 1,
        start_delay: const_curve(0.0, 0.0),
        simulation_space: 1,
        custom_space_reference: ptr(0),
        scaling_mode: 0,
        unknown_116: 0,
        initial: InitialModule {
            enabled: true,
            start_lifetime: const_curve(5.0, 2.0),
            start_speed: const_curve(0.0, 1.0),
            start_color: decoded_minmax_gradient(0, [1.0; 4], [1.0, 0.663, 0.525, 0.227], &white(), &white()),
            start_size_x: const_curve(7.0, 6.0),
            start_size_y: const_curve(1.0, 1.0),
            start_size_z: const_curve(1.0, 1.0),
            start_rotation_x: const_curve(0.0698, 0.0),
            start_rotation_y: const_curve(1.5708, 0.0),
            start_rotation_z: const_curve(0.0, 1.5708),
            unknown_840: 0.0,
            unknown_844: 0,
            max_particles: 700,
            unknown_852_860: [0, 0, 0],
            size_3d: false,
            rotation_3d: false,
            gravity_modifier: const_curve(0.0, 0.0),
        },
        shape: ShapeModule {
            enabled: true,
            shape_type: 5,
            angle: 8.43,
            length: 5.0,
            box_thickness: [0.0, 0.0, 0.0],
            radius_thickness: 1.0,
            donut_radius: 0.2,
            position: [0.0, 0.0, 0.0],
            rotation: [0.0, 0.0, 0.0],
            scale: [2.0, 0.0, 0.0],
            unknown_984_1000: [0, 0, 0, 0, 0],
            unknown_1004: const_curve(1.0, 1.0),
            unknown_1048_1132: [0; 22],
            unknown_1136: 257,
            unknown_1140_1148: [0.0, 0.0, 2.25],
            radius: 1.0,
            unknown_1156_1160: [0, 0],
            unknown_1164: const_curve(1.0, 1.0),
            arc: 360.0,
            unknown_1212_1216: [0, 0],
            unknown_1220: const_curve(1.0, 1.0),
        },
        emission: EmissionModule {
            enabled: true,
            rate_over_time: const_curve(55.0, 10.0),
            rate_over_distance: const_curve(0.0, 0.0),
            unknown_1356: 0,
            bursts: spec.bursts.iter().map(|b| Burst {
                time: b.time,
                count: decoded_minmax(&b.count),
                cycles: b.cycles,
                interval: b.interval,
                probability: b.probability,
            }).collect(),
        },
        size_over_lifetime: SizeOverLifetimeModule {
            enabled: true,
            x: decoded_minmax(&CurveSpec::curved(1, 1.0, 1.0,
                vec![key(0.0, 1.0, 0.0, 0.0, 0, 0.0, 0.0), key(1.0, 0.0, -2.0, -2.0, 0, 0.0, 0.0)],
                vec![key(0.0, 0.0, 0.0, 1.0, 0, 0.0, 0.0), key(1.0, 1.0, 1.0, 0.0, 0, 0.0, 0.0)])),
            y: decoded_minmax(&CurveSpec::curved(1, 1.0, 1.0,
                vec![key(0.0, 0.0, 0.0, 1.0, 0, 0.0, 0.0), key(1.0, 1.0, 1.0, 0.0, 0, 0.0, 0.0)], Vec::new())),
            z: decoded_minmax(&CurveSpec::curved(1, 1.0, 1.0,
                vec![key(0.0, 0.0, 0.0, 1.0, 0, 0.0, 0.0), key(1.0, 1.0, 1.0, 0.0, 0, 0.0, 0.0)], Vec::new())),
            separate_axes: false,
        },
        rotation_over_lifetime: RotationOverLifetimeModule {
            enabled: false,
            x: const_curve(0.0, 0.0),
            y: const_curve(0.0, 0.0),
            z: const_curve(0.7854, 0.7854),
            separate_axes: false,
        },
        color_over_lifetime: ColorOverLifetimeModule {
            enabled: true,
            color: decoded_minmax_gradient(1, [1.0; 4], [1.0; 4], &{
                let mut g = white(); g.colors[0] = [0.997, 1.0, 0.816, 0.0]; g.colors[1] = [1.0, 0.861, 0.684, 0.0]; g
            }, &{
                let mut g = white(); g.colors[0] = [0.997, 1.0, 0.816, 0.0]; g.colors[1] = [1.0, 0.861, 0.684, 0.0]; g
            }),
        },
        texture_sheet: TextureSheetModule {
            enabled: false,
            mode: 0,
            time_mode: 0,
            fps: 30.0,
            frame_over_time: decoded_minmax(&CurveSpec::curved(1, 0.9999, 0.9999,
                vec![key(0.0, 0.0, 0.0, 1.0, 0, 0.0, 0.0), key(1.0, 1.0, 1.0, 0.0, 0, 0.0, 0.0)], Vec::new())),
            start_frame: const_curve(0.0, 0.0),
            unknown_2340: 0,
            unknown_2344: 1.0,
            tiles_x: 1,
            tiles_y: 1,
            animation_type: 0,
            row_index: 0,
            cycles: 1.0,
            unknown_2368_2396: [0; 8],
        },
        velocity_over_lifetime: VelocityOverLifetimeModule {
            enabled: true,
            x: decoded_minmax(&CurveSpec::curved(3, 30.0, -30.0, Vec::new(), Vec::new())),
            y: decoded_minmax(&CurveSpec::curved(3, 8.0, -8.0, Vec::new(), Vec::new())),
            z: const_curve(0.0, 0.0),
            orbital_x: const_curve(0.0, 0.0),
            orbital_y: const_curve(0.0, 0.0),
            orbital_z: const_curve(0.0, 0.0),
            offset_x: const_curve(0.0, 0.0),
            offset_y: const_curve(0.0, 0.0),
            offset_z: const_curve(0.0, 0.0),
            radial: const_curve(0.0, 0.0),
            speed_modifier: const_curve(0.1, 1.0),
            world_space: false,
        },
        inherit_velocity: InheritVelocityModule {
            enabled: false,
            mode: 0,
            multiplier: const_curve(0.0, 0.0),
            unknown_2944: 0,
            unknown_2948: const_curve(0.0, 1.0),
            unknown_2992_2996: [3.0, 2.0],
        },
        force_over_lifetime: ForceOverLifetimeModule {
            enabled: false,
            x: const_curve(55.0, 0.0),
            y: const_curve(0.0, 0.0),
            z: const_curve(0.0, 0.0),
            world_space: false,
        },
        external_forces: ExternalForcesModule {
            enabled: false,
            multiplier: const_curve(66.0, 1.0),
            unknown_3188_3196: [0, -1, 0],
        },
        limit_velocity: LimitVelocityModule {
            enabled: false,
            x: const_curve(1.0, 1.0),
            y: const_curve(1.0, 1.0),
            z: const_curve(1.0, 1.0),
            magnitude: const_curve(1.0, 1.0),
            unknown_3380: 1,
            dampen: 0.0,
            drag: const_curve(36.7, 0.0),
        },
        noise: NoiseModule {
            enabled: true,
            strength_x: const_curve(0.04, 1.0),
            strength_y: const_curve(1.0, 1.0),
            strength_z: const_curve(1.0, 1.0),
            separate_axes: false,
            frequency: 0.7,
            damping: 0.0,
            octaves: 2,
            octave_multiplier: 0.5,
            octave_scale: 1.0,
            quality: 2,
            scroll_speed: const_curve(-0.04, 0.0),
            unknown_3640: decoded_minmax(&CurveSpec::curved(1, 1.0, 1.0,
                vec![key(0.0, -1.0, 0.0, 2.0, 0, 0.0, 0.0), key(1.0, 1.0, 2.0, 0.0, 0, 0.0, 0.0)], Vec::new())),
            unknown_3740: decoded_minmax(&CurveSpec::curved(1, 1.0, 1.0,
                vec![key(0.0, -1.0, 0.0, 2.0, 0, 0.0, 0.0), key(1.0, 1.0, 2.0, 0.0, 0, 0.0, 0.0)], Vec::new())),
            unknown_3840: decoded_minmax(&CurveSpec::curved(1, 1.0, 1.0,
                vec![key(0.0, -1.0, 0.0, 2.0, 0, 0.0, 0.0), key(1.0, 1.0, 2.0, 0.0, 0, 0.0, 0.0)], Vec::new())),
            unknown_3940: 0,
            unknown_3944: const_curve(1.0, 1.0),
            unknown_3988: const_curve(0.0, 0.0),
            unknown_4032: const_curve(0.0, 0.0),
            unknown_4076: 0,
            unknown_4080: decoded_minmax(&CurveSpec::curved(3, 0.2, 1.0, Vec::new(), Vec::new())),
            unknown_4124: decoded_minmax(&CurveSpec::curved(3, 0.1, 4.0, Vec::new(), Vec::new())),
            unknown_4168: decoded_minmax(&CurveSpec::curved(3, 0.1, 4.0, Vec::new(), Vec::new())),
            unknown_4212: 0,
            unknown_4216: 1.0,
            unknown_4220: 0,
        },
        rotation_by_speed: RotationBySpeedModule {
            enabled: false,
            x: const_curve(0.0, 0.0),
            y: const_curve(0.0, 0.0),
            z: const_curve(0.7854, 0.7854),
            unknown_4360_4364: [0, 0],
            unknown_4368: 1.0,
        },
        color_by_speed: ColorBySpeedModule {
            enabled: false,
            color: decoded_minmax_gradient(1, [1.0; 4], [1.0; 4], &white(), &white()),
        },
        collision: CollisionModule {
            enabled: false,
            unknown_4744: 1.0,
            unknown_4748_4760: [0, 0, 0, 65_536],
            unknown_4764: 0,
            unknown_references_4768: spec.first_refs.clone(),
            unknown_4844: const_curve(0.0, 0.0),
            unknown_4888: const_curve(1.0, 1.0),
            unknown_4932: const_curve(0.0, 0.0),
            unknown_4976_4984: [0.0, 10_000.0, 1.0],
            unknown_4988_4996: [-1, 256, 0],
            unknown_5000: 0.5,
            unknown_5004_5028: [0; 7],
            unknown_5032: 1.0,
            unknown_references_5036: spec.second_refs.clone(),
        },
        sub_emitters: SubEmittersModule {
            unknown_5112_5128: [0; 5],
            enabled: false,
            unknown_5136: 0,
            unknown_5140: 1.0,
            unknown_5144: 0,
            unknown_5148: 0.0,
            unknown_5152: 0,
            unknown_5156: 0,
            unknown_5160: 0,
            unknown_5164: 0x0101_0101,
            unknown_5168: const_curve(1.0, 1.0),
            unknown_5212: const_curve(1.0, 1.0),
            unknown_5256: 20,
        },
        trails: TrailsModule {
            enabled: false,
            unknown_5264: 0,
            unknown_5268: 1.0,
            unknown_5272: const_curve(1.0, 1.0),
            unknown_5316: 0.2,
            unknown_5320: 0,
            unknown_5324_5328: [1.0, 1.0],
            unknown_5332: 1,
            unknown_5336: 0.5,
            unknown_5340: 65_792,
            unknown_5344: 1,
            unknown_5348: decoded_minmax_gradient(0, [1.0; 4], [1.0; 4], &white(), &white()),
            unknown_5712: const_curve(1.0, 1.0),
            unknown_5756: decoded_minmax_gradient(0, [1.0; 4], [1.0; 4], &white(), &white()),
            unknown_6120_6124: [0, 0],
            unknown_6128: 4,
            unknown_6132: decoded_minmax_gradient(0, [1.0; 4], [1.0; 4], &white(), &white()),
            unknown_6496: const_curve(0.0, 0.0),
            unknown_6540: const_curve(0.0, 0.0),
            unknown_6584: const_curve(0.0, 0.0),
            unknown_6628: const_curve(0.0, 0.0),
            unknown_6672: 0,
            unknown_6676: 4,
            unknown_6680: decoded_minmax_gradient(0, [1.0; 4], [1.0; 4], &white(), &white()),
            unknown_7044: const_curve(0.0, 0.0),
            unknown_7088: const_curve(0.0, 0.0),
            unknown_7132: const_curve(0.0, 0.0),
            unknown_7176: const_curve(0.0, 0.0),
        },
    }
}

#[test]
fn decodes_a_system_with_a_distinct_value_in_every_named_field() {
    let spec = system_spec(
        vec![BurstSpec {
            time: 2.49,
            count: CurveSpec::curved(3, 5.0, 3.0, Vec::new(), Vec::new()),
            cycles: 0,
            interval: 1.65,
            probability: 0.59,
        }],
        vec![ptr(0); 6],
        vec![ptr(0); 6],
    );
    let bytes = system_bytes(&spec);
    let decoded: ParticleSystem = decode_one(ClassId::PARTICLE_SYSTEM, bytes, false).unwrap();
    assert_eq!(decoded, expected_system(&spec));
}

#[test]
fn decodes_bursts_and_lists_of_zero_one_and_several_entries() {
    for (bursts, first, second) in [
        (Vec::new(), Vec::new(), Vec::new()),
        (
            vec![BurstSpec { time: 0.0, count: c(10.0, 0.0), cycles: 1, interval: 0.01, probability: 1.0 }],
            vec![ptr(0)],
            vec![ptr(0)],
        ),
        (
            vec![
                BurstSpec { time: 0.0, count: c(1.0, 30.0), cycles: 2, interval: 0.5, probability: 0.5 },
                BurstSpec { time: 1.0, count: c(2.0, 40.0), cycles: 3, interval: 0.25, probability: 0.75 },
                BurstSpec { time: 2.0, count: c(3.0, 50.0), cycles: 4, interval: 0.125, probability: 0.25 },
            ],
            vec![ptr(1), ptr(2), ptr(3)],
            vec![ptr(4), ptr(5)],
        ),
    ] {
        let spec = system_spec(bursts, first, second);
        let bytes = system_bytes(&spec);
        let decoded: ParticleSystem = decode_one(ClassId::PARTICLE_SYSTEM, bytes, false).unwrap();
        assert_eq!(decoded, expected_system(&spec));
    }
}

#[test]
fn every_truncated_system_and_renderer_fails() {
    let spec = system_spec(Vec::new(), Vec::new(), Vec::new());
    let bytes = system_bytes(&spec);
    for end in 0..bytes.len() {
        let error = decode_one::<ParticleSystem>(ClassId::PARTICLE_SYSTEM, bytes[..end].to_vec(), false).unwrap_err();
        assert!(
            matches!(error, SerializedError::Truncated { .. } | SerializedError::InvalidCount { .. } | SerializedError::InvalidEnum { .. }),
            "system prefix {end}: {error}"
        );
    }
    let tail = RendererTail {
        streams: vec![vec![1, 2, 3]],
        between: 0,
        second: vec![vec![4]],
        meshes: vec![ptr(0); 4],
        weights: [1.0, 0.0, 0.0, 0.0],
    };
    let bytes = renderer_bytes(false, &[ptr(1)], &tail);
    for end in 0..bytes.len() {
        let error = decode_one::<ParticleSystemRenderer>(ClassId::PARTICLE_SYSTEM_RENDERER, bytes[..end].to_vec(), false).unwrap_err();
        assert!(
            matches!(error, SerializedError::Truncated { .. } | SerializedError::InvalidCount { .. }),
            "renderer prefix {end}: {error}"
        );
    }
}

#[test]
fn rejects_an_oversized_count() {
    let mut bytes = system_bytes(&system_spec(Vec::new(), Vec::new(), Vec::new()));
    // The burst count is the first i32 after the rate-over-distance curve; find it by
    // scanning for the zero count we wrote: corrupt the header instead, which is simpler.
    // Corrupt the burst list count by rebuilding a minimal object: a burst count of
    // 1_000_000 cannot fit in the bytes that follow.
    let mut w = ObjectWriter::new(false);
    w.pptr(ptr(19086)).f32(2.5).f32(0.75);
    w.i32(0).i32(0).i32(0).f32(0.0).f32(1.0).i32(0);
    w.u8(1).u8(1).u8(1).u8(0).align();
    w.i32(1);
    minmax_curve(&mut w, &c(0.0, 0.0));
    w.i32(1).pptr(ptr(0)).i32(0).i32(0);
    write_initial(&mut w);
    write_shape(&mut w);
    w.i32(1);
    minmax_curve(&mut w, &c(55.0, 10.0));
    minmax_curve(&mut w, &c(0.0, 0.0));
    w.i32(0);
    w.i32(1_000_000);
    let _ = &mut bytes;
    let error = decode_one::<ParticleSystem>(ClassId::PARTICLE_SYSTEM, w.finish(), false).unwrap_err();
    assert!(matches!(error, SerializedError::InvalidCount { .. }), "{error}");
}

#[test]
fn rejects_burst_count_that_fits_only_at_sixteen_bytes_per_entry() {
    let mut bytes = vec![0; 20];
    bytes[..4].copy_from_slice(&1_i32.to_le_bytes());
    let mut reader = ObjectReader::new(&bytes, false);
    let error = worldrunner_unity_serialized::particles::common::read_bursts(&mut reader)
        .unwrap_err();
    assert!(matches!(error, SerializedError::InvalidCount { .. }), "{error}");
}
