//! Byte layout and validation of the temporal reconstruction uniform block.
use crate::{PostError, TaaSettings, TemporalBlock};

const REJECTED: Result<(), PostError> = Err(PostError::UnsupportedProfile(
    "temporal reconstruction block",
));

fn block() -> TemporalBlock {
    TemporalBlock {
        render: [13, 7],
        output: [20, 11],
        jitter: [0.25, -0.375],
        phase_count: 8,
        settings: TaaSettings {
            history_weight: 0.75,
            clip_scale: 1.5,
        },
        history_valid: true,
    }
}

#[test]
fn a_valid_block_validates() {
    assert_eq!(block().validate(), Ok(()));
    let full = TemporalBlock {
        output: [1 << 24, 1],
        jitter: [1.0, -1.0],
        ..block()
    };
    assert_eq!(full.validate(), Ok(()));
}

#[test]
fn non_finite_or_out_of_range_values_are_rejected_before_any_byte_is_made() {
    let mut cases = Vec::new();
    for bad in [f32::NAN, f32::INFINITY, f32::NEG_INFINITY, 1.001, -2.0] {
        cases.push(TemporalBlock {
            jitter: [bad, 0.0],
            ..block()
        });
        cases.push(TemporalBlock {
            jitter: [0.0, bad],
            ..block()
        });
    }
    for bad in [f32::NAN, f32::INFINITY, -0.1, 0.995] {
        cases.push(TemporalBlock {
            settings: TaaSettings::new(bad),
            ..block()
        });
    }
    for bad in [f32::NAN, f32::INFINITY, 0.1, 3.0] {
        cases.push(TemporalBlock {
            settings: TaaSettings {
                clip_scale: bad,
                ..TaaSettings::DEFAULT
            },
            ..block()
        });
    }
    for render in [[0, 7], [13, 0], [(1 << 24) + 1, 7]] {
        cases.push(TemporalBlock { render, ..block() });
        cases.push(TemporalBlock {
            output: render,
            ..block()
        });
    }
    cases.push(TemporalBlock {
        phase_count: 0,
        ..block()
    });
    for case in cases {
        assert_eq!(case.validate(), REJECTED, "{case:?}");
        assert!(case.to_bytes().is_err(), "{case:?}");
    }
}
