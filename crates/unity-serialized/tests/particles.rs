#[path = "support/decode.rs"]
mod decode;
mod support;
#[path = "support/writer.rs"]
mod writer;

use decode::decode_one;
use worldrunner_unity_serialized::{
    ClassId, SerializedError,
    graphics::{Renderer, RendererSettings},
    object::{ObjectReader, PPtr},
    particles::{
        AnimationCurve, Burst, CollisionModule, ColorBySpeedModule, ColorOverLifetimeModule,
        EmissionModule, ExternalForcesModule, ForceOverLifetimeModule, Gradient,
        InheritVelocityModule, InitialModule, Keyframe, LimitVelocityModule, MinMaxCurve,
        MinMaxGradient, NoiseModule, ParticleSystem, ParticleSystemRenderer, RotationBySpeedModule,
        RotationOverLifetimeModule, ShapeModule, SizeOverLifetimeModule, TextureSheetModule,
        TrailsModule, UnknownModuleBlockA, VelocityOverLifetimeModule,
    },
    write::ObjectWriter,
};
use writer::{
    BurstSpec, CurveSpec, GradientSpec, Key, bursts, gradient, minmax_curve, minmax_gradient, refs,
};

const fn ptr(path_id: i64) -> PPtr {
    PPtr {
        file_id: 0,
        path_id,
    }
}

fn key(
    [time, value, in_slope, out_slope]: [f32; 4],
    weighted_mode: i32,
    [in_weight, out_weight]: [f32; 2],
) -> Key {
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

/// Writes a length-prefixed byte list, padded to four bytes.
fn byte_list(w: &mut ObjectWriter, bytes: &[u8]) {
    w.byte_array(bytes).unwrap();
}

/// Writes the fields every renderer starts with, with `materials` as the material list and
/// fixed distinct values for the rest. The expected values live in the test that uses it.
fn renderer_base(w: &mut ObjectWriter, materials: &[PPtr]) {
    w.pptr(PPtr {
        file_id: 0,
        path_id: 8,
    })
    .u8(1);
    // Twelve byte-sized settings, 1 through 12, then padding.
    w.bytes(&[1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12]).align();
    w.i16(-1).align().f32(0.25).u32(u32::MAX).i32(-3);
    w.u16(65_535)
        .u16(7)
        .floats(&[1.0, 1.0, 0.0, 0.0])
        .floats(&[2.0, 2.0, 0.5, 0.5]);
    w.pptrs(materials).unwrap();
    w.u16(1)
        .u16(2)
        .pptr(PPtr {
            file_id: 0,
            path_id: 11,
        })
        .pptr(PPtr {
            file_id: 0,
            path_id: 12,
        })
        .pptr(PPtr {
            file_id: 0,
            path_id: 13,
        })
        .align();
    w.i32(9).i16(-2).i16(5).i32(1);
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
    w.f32(0.0)
        .f32(0.5)
        .f32(0.0)
        .f32(0.0)
        .f32(0.0)
        .f32(0.0)
        .f32(1.0)
        .f32(0.0);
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
    assert_eq!(
        decoded.unknown_byte_list_after_streams,
        tail.second.concat()
    );
    assert_eq!(decoded.meshes, tail.meshes);
    assert_eq!(
        decoded.mesh_weights.map(f32::to_bits),
        tail.weights.map(f32::to_bits)
    );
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
    assert_eq!(decoded.renderer, expected_renderer_base(materials.to_vec()));
    assert_eq!(decoded.vertex_streams, tail.streams.concat());
    assert_eq!(
        decoded.unknown_byte_list_after_streams,
        tail.second.concat()
    );
    assert_eq!(decoded.meshes, tail.meshes);
    assert_eq!(
        decoded.mesh_weights.map(f32::to_bits),
        tail.weights.map(f32::to_bits)
    );
}

#[test]
fn decodes_a_minmax_curve_of_each_mode() {
    for mode in [0, 1, 2, 3] {
        let spec = CurveSpec::curved(
            mode,
            9.0,
            -9.0,
            vec![key([0.0, 1.0, 0.1, 0.2], 0, [0.3, 0.4])],
            vec![key([0.5, 2.0, 0.5, 0.6], 1, [0.7, 0.8])],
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
        assert_eq!(
            Gradient::read(&mut reader).unwrap(),
            decoded_gradient(&spec),
            "mode {mode}"
        );
    }
}

#[test]
fn rejects_an_unknown_curve_mode() {
    let mut w = ObjectWriter::new(false);
    minmax_curve(
        &mut w,
        &CurveSpec::curved(4, 1.0, 0.0, Vec::new(), Vec::new()),
    );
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
            key([0.0, 0.0, 0.0, 1.0], 0, [1.0, 1.0]),
            key([0.5, 0.5, 1.0, 1.0], 0, [1.0, 1.0]),
            key([1.0, 1.0, 1.0, 0.0], 0, [1.0, 1.0]),
        ],
        vec![key([0.0, 0.25, 0.0, 0.0], 0, [0.0, 0.0])],
    );
    let mut w = ObjectWriter::new(false);
    minmax_curve(&mut w, &long);
    w.i32(77);
    let bytes = w.finish();
    let mut reader = worldrunner_unity_serialized::object::ObjectReader::new(&bytes, false);
    assert_eq!(
        MinMaxCurve::read(&mut reader).unwrap(),
        decoded_minmax(&long)
    );
    assert_eq!(reader.i32().unwrap(), 77);
}

// ---------------------------------------------------------------------------
// System builder: writes every field in order with distinct values.
// ---------------------------------------------------------------------------

#[path = "particle_cases/system.rs"]
mod system_tests;
