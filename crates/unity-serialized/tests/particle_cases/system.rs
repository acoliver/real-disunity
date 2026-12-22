use super::*;
#[path = "system_support.rs"]
mod support;
use support::*;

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
            vec![BurstSpec {
                time: 0.0,
                count: c(10.0, 0.0),
                cycles: 1,
                interval: 0.01,
                probability: 1.0,
            }],
            vec![ptr(0)],
            vec![ptr(0)],
        ),
        (
            vec![
                BurstSpec {
                    time: 0.0,
                    count: c(1.0, 30.0),
                    cycles: 2,
                    interval: 0.5,
                    probability: 0.5,
                },
                BurstSpec {
                    time: 1.0,
                    count: c(2.0, 40.0),
                    cycles: 3,
                    interval: 0.25,
                    probability: 0.75,
                },
                BurstSpec {
                    time: 2.0,
                    count: c(3.0, 50.0),
                    cycles: 4,
                    interval: 0.125,
                    probability: 0.25,
                },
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
        let error =
            decode_one::<ParticleSystem>(ClassId::PARTICLE_SYSTEM, bytes[..end].to_vec(), false)
                .unwrap_err();
        assert!(
            matches!(
                error,
                SerializedError::Truncated { .. }
                    | SerializedError::InvalidCount { .. }
                    | SerializedError::InvalidEnum { .. }
            ),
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
        let error = decode_one::<ParticleSystemRenderer>(
            ClassId::PARTICLE_SYSTEM_RENDERER,
            bytes[..end].to_vec(),
            false,
        )
        .unwrap_err();
        assert!(
            matches!(
                error,
                SerializedError::Truncated { .. } | SerializedError::InvalidCount { .. }
            ),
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
    let error =
        decode_one::<ParticleSystem>(ClassId::PARTICLE_SYSTEM, w.finish(), false).unwrap_err();
    assert!(
        matches!(error, SerializedError::InvalidCount { .. }),
        "{error}"
    );
}

#[test]
fn rejects_burst_count_that_fits_only_at_sixteen_bytes_per_entry() {
    let mut bytes = vec![0; 20];
    bytes[..4].copy_from_slice(&1_i32.to_le_bytes());
    let mut reader = ObjectReader::new(&bytes, false);
    let error =
        worldrunner_unity_serialized::particles::common::read_bursts(&mut reader).unwrap_err();
    assert!(
        matches!(error, SerializedError::InvalidCount { .. }),
        "{error}"
    );
}
