use super::*;
use worldrunner_render_plan::{SceneLocalLight, SceneTint};

fn point(position_millimeters: [i64; 3], range_millimeters: u32) -> SceneLocalLight {
    SceneLocalLight::new(SceneLocalLightParts {
        kind: SceneLocalLightKind::Point,
        position_millimeters,
        color: SceneTint::WHITE,
        intensity_micro: 1_000_000,
        range_millimeters,
        decay_micro: 1_000_000,
        specular_scale_micro: 1_000_000,
        layer_mask: u32::MAX,
    })
    .unwrap()
}

#[test]
fn frame_diagnostics_count_dropped_lights_and_capacity_headroom() {
    let mut black = point([0, 0, 0], 100).parts();
    black.color = SceneTint::new([0; 3]).unwrap();
    let mut zero_mask = point([0, 0, 0], 100).parts();
    zero_mask.layer_mask = 0;
    let mut zero_energy = point([0, 0, 0], 100).parts();
    zero_energy.intensity_micro = 0;
    let lights = SceneLocalLights::new(
        [point([0, 0, 0], 100).parts(), black, zero_mask, zero_energy]
            .into_iter()
            .map(|parts| worldrunner_render_plan::SceneLocalLight::new(parts).unwrap())
            .collect(),
    )
    .unwrap();

    let stats = LocalLightFrameStatistics::from_lights(&lights, 128);

    assert_eq!(stats.submitted_records, 4);
    assert_eq!(stats.active_records, 1);
    assert_eq!(stats.dropped_zero_energy, 1);
    assert_eq!(stats.dropped_black, 1);
    assert_eq!(stats.dropped_zero_mask, 1);
    assert_eq!(stats.capacity_headroom, MAXIMUM_LOCAL_LIGHTS - 1);
    assert_eq!(stats.packed_bytes, 32 + 3 * AXIS_WORDS * 4 + RECORD_BYTES);
    assert_eq!(stats.bytes_uploaded, 128);
}

fn integer(bytes: &[u8], at: usize) -> u32 {
    u32::from_le_bytes(bytes[at..at + 4].try_into().unwrap())
}

// Read the packed header and intersect the same axis words as the fragment shader.
fn candidates(bytes: &[u8], position: Vec3) -> u32 {
    (0..3)
        .map(|axis| {
            let origin = f32::from_bits(integer(bytes, 4 * axis));
            let scale = f32::from_bits(integer(bytes, 16 + 4 * axis));
            let slab = ((position[axis] - origin) * scale).clamp(0.0, f32::from(BINS - 1));
            let bin = (0..BINS).rfind(|&i| f32::from(i) <= slab).unwrap();
            integer(
                bytes,
                HEADER_BYTES + 4 * (axis * AXIS_WORDS + usize::from(bin) * WORDS),
            )
        })
        .fold(u32::MAX, |a, b| a & b)
}

#[test]
fn sparse_slabs_keep_every_light_in_range_at_edges_and_with_an_outlier() {
    let authored = [
        point([-1_000, 0, 0], 1_000),
        point([29_750, 0, 0], 500),
        point([30_250, 0, 0], 500),
        point([30_000, 8_000, 0], 250),
        point([1_021_000, 0, 0], 1_000),
    ];
    let (bytes, _) = pack(&SceneLocalLights::new(authored.to_vec()).unwrap());
    assert_eq!(integer(&bytes, 12), 1);
    // The x bounds [-2, 1022] give a first interior slab edge at x = 30 m.
    for (position, expected) in [
        (Vec3::new(29.999, 0.0, 0.0), 0b00110),
        (Vec3::new(30.001, 0.0, 0.0), 0b00110),
        (Vec3::new(30.0, 8.0, 0.0), 0b01000),
        (Vec3::new(1021.5, 0.0, 0.0), 0b10000),
        (Vec3::new(-2.001, 0.0, 0.0), 0),
        (Vec3::new(1022.001, 0.0, 0.0), 0),
        (Vec3::new(30.0, 0.0, 1.001), 0),
    ] {
        let brute = authored.iter().enumerate().fold(0, |mask, (index, lamp)| {
            let p = lamp.parts();
            let center = p
                .position_millimeters
                .map(|mm| f64::from(i32::try_from(mm).unwrap()) / 1000.0);
            let delta = glam::DVec3::from_array(center) - position.as_dvec3();
            let range = f64::from(p.range_millimeters) / 1000.0;
            if delta.length_squared() < range * range {
                mask | (1 << index)
            } else {
                mask
            }
        });
        let culled = candidates(&bytes, position);
        assert_eq!(brute, expected, "fixture at {position}");
        assert_eq!(culled & brute, brute, "missing light at {position}");
        assert_ne!(culled, 0b11111, "slabs did not cull at {position}");
    }
}

#[test]
fn adjacent_authored_millimetres_stay_distinct_at_the_position_limit() {
    use worldrunner_render_plan::MAXIMUM_LOCAL_LIGHT_POSITION_MM;
    let edge = i64::try_from(MAXIMUM_LOCAL_LIGHT_POSITION_MM).unwrap();
    for sign in [-1, 1] {
        let outer = millimeter_to_meter(sign * edge);
        let inner = millimeter_to_meter(sign * (edge - 1));
        assert!((0.0005..0.0015).contains(&(outer - inner).abs()));
    }
}

#[test]
fn zero_local_lights_buffer_counts_while_it_lives() {
    use worldrunner_render_gpu::census::ResourceClass;
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = crate::device::GpuContext::shared_for_test().unwrap();
    let census = context.submission().census().clone();
    let before = census.snapshot();
    let buffer = zero_buffer(context.device(), &census).unwrap();
    assert_eq!(buffer.size(), BYTES);
    let snapshot = census.snapshot();
    assert_eq!(
        snapshot.get(ResourceClass::Uniform) - before.get(ResourceClass::Uniform),
        BYTES,
        "the immutable zero local lights count as a uniform buffer"
    );
    assert!(
        snapshot
            .owners()
            .contains(&("immutable zero local lights".to_owned(), BYTES))
    );
    drop(buffer);
    assert_eq!(census.snapshot(), before);
}
