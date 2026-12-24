//! GPU acceptance tests for prepared level copies and reductions.
mod level_reducer_support;
use level_reducer_support::*;
use worldrunner_render_post::FrameError;
use worldrunner_render_scene::compositor::{
    GameLevel, LevelReducerError, ReduceKernel, ReduceRequest,
};
use worldrunner_render_scene::wgpu;

#[test]
fn linear_copy_preserves_every_channel() {
    let _s = worldrunner_render_scene::test_support::SceneTestSession::acquire();
    let p = source_level(0);
    let shared = script(
        [8, 8],
        2,
        2,
        &[p, destination_level(0)],
        &[
            fill_level(0),
            Step::Reduce(request(p, destination_level(0), ReduceKernel::CopyLinear)),
        ],
    );
    let rig = run(&shared).unwrap();
    assert_copy(&rig, 0, ReduceKernel::CopyLinear);
}
#[test]
fn srgb_copy_round_trips_each_channel() {
    let _s = worldrunner_render_scene::test_support::SceneTestSession::acquire();
    let p = source_level(0);
    let shared = script(
        [8, 8],
        2,
        2,
        &[p, destination_level(0)],
        &[
            fill_level(0),
            Step::Reduce(request(p, destination_level(0), ReduceKernel::CopySrgb)),
        ],
    );
    let rig = run(&shared).unwrap();
    assert_copy(&rig, 0, ReduceKernel::CopySrgb);
}

#[test]
fn linear_average_averages_four_texels_per_channel() {
    let _s = worldrunner_render_scene::test_support::SceneTestSession::acquire();
    let p = source_level(0);
    let shared = script(
        [8, 8],
        2,
        1,
        &[p, source_level(1)],
        &[
            fill_level(0),
            Step::Reduce(request(p, source_level(1), ReduceKernel::AverageLinear)),
        ],
    );
    let rig = run(&shared).unwrap();
    let texture = rig.renderer.game_targets().texture(TARGET).unwrap();
    let out = read_level(&rig, &texture, source_level(1));
    assert_linear_average(&filled(8, 8), &out, 8, 8);
}
#[test]
fn srgb_average_averages_in_linear_light() {
    let _s = worldrunner_render_scene::test_support::SceneTestSession::acquire();
    let p = source_level(0);
    let shared = script(
        [8, 8],
        2,
        1,
        &[p, source_level(1)],
        &[
            fill_level(0),
            Step::Reduce(request(p, source_level(1), ReduceKernel::AverageSrgb)),
        ],
    );
    let rig = run(&shared).unwrap();
    let texture = rig.renderer.game_targets().texture(TARGET).unwrap();
    let out = read_level(&rig, &texture, source_level(1));
    for y in 0..4 {
        for x in 0..4 {
            let inputs = [
                texel(x * 2, y * 2),
                texel(x * 2 + 1, y * 2),
                texel(x * 2, y * 2 + 1),
                texel(x * 2 + 1, y * 2 + 1),
            ];
            let expected: [u8; 4] = std::array::from_fn(|c| {
                if c == 3 {
                    let sum: u16 = inputs.iter().map(|v| u16::from(v[c])).sum();
                    u8::try_from((sum + 2) / 4).unwrap()
                } else {
                    srgb_encode(inputs.iter().map(|v| srgb_decode(v[c])).sum::<f64>() / 4.0)
                }
            });
            assert!(
                out[(y * 4 + x) as usize]
                    .iter()
                    .zip(expected)
                    .all(|(a, e)| a.abs_diff(e) <= 1),
                "({x},{y})"
            );
        }
    }
}

#[test]
fn three_level_chain_averages_from_stored_bytes() {
    let _s = worldrunner_render_scene::test_support::SceneTestSession::acquire();
    let a = source_level(0);
    let b = source_level(1);
    let c = source_level(2);
    let shared = script(
        [16, 16],
        3,
        1,
        &[a, b, c],
        &[
            fill_level(0),
            Step::Reduce(request(a, b, ReduceKernel::AverageLinear)),
            Step::Reduce(request(b, c, ReduceKernel::AverageLinear)),
        ],
    );
    let rig = run(&shared).unwrap();
    let texture = rig.renderer.game_targets().texture(TARGET).unwrap();
    let zero = read_level(&rig, &texture, a);
    assert_eq!(zero, filled(16, 16));
    let one = read_level(&rig, &texture, b);
    let two = read_level(&rig, &texture, c);
    assert_linear_average(&zero, &one, 16, 16);
    assert_linear_average(&one, &two, 8, 8);
}

#[test]
fn extent_not_multiple_of_group_checks_the_last_row_and_column() {
    let _s = worldrunner_render_scene::test_support::SceneTestSession::acquire();
    let source = source_level(0);
    let destination = source_level(1);
    let shared = script(
        [40, 24],
        2,
        1,
        &[source, destination],
        &[
            fill_level(0),
            Step::Reduce(request(source, destination, ReduceKernel::AverageLinear)),
        ],
    );
    let rig = run(&shared).unwrap();
    let texture = rig.renderer.game_targets().texture(TARGET).unwrap();
    let output = read_level(&rig, &texture, destination);
    assert_linear_average(&filled(40, 24), &output, 40, 24);
}
#[test]
fn one_row_average_repeats_the_missing_source_row() {
    let _s = worldrunner_render_scene::test_support::SceneTestSession::acquire();
    let a = source_level(0);
    let b = source_level(1);
    let shared = script(
        [16, 1],
        2,
        1,
        &[a, b],
        &[
            fill_level(0),
            Step::Reduce(request(a, b, ReduceKernel::AverageLinear)),
        ],
    );
    let rig = run(&shared).unwrap();
    let texture = rig.renderer.game_targets().texture(TARGET).unwrap();
    let out = read_level(&rig, &texture, b);
    assert_linear_average(&filled(16, 1), &out, 16, 1);
}
#[test]
fn nonzero_layer_is_written_without_touching_layer_zero() {
    let _s = worldrunner_render_scene::test_support::SceneTestSession::acquire();
    let a = GameLevel { layer: 1, mip: 0 };
    let b = GameLevel { layer: 1, mip: 1 };
    let shared = script(
        [8, 8],
        2,
        2,
        &[a, b],
        &[
            Step::Fill(a),
            Step::Reduce(request(a, b, ReduceKernel::AverageLinear)),
        ],
    );
    let rig = run(&shared).unwrap();
    let texture = rig.renderer.game_targets().texture(TARGET).unwrap();
    assert_eq!(read_level(&rig, &texture, a), filled(8, 8));
    let reduced = read_level(&rig, &texture, b);
    assert_linear_average(&filled(8, 8), &reduced, 8, 8);
    for mip in 0..2 {
        assert!(
            read_level(&rig, &texture, GameLevel { layer: 0, mip })
                .iter()
                .all(|value| *value == [0; 4]),
            "layer 0 mip {mip} stays untouched"
        );
    }
}

#[test]
fn source_planned_after_destination_is_unstaged_on_first_frame() {
    let _s = worldrunner_render_scene::test_support::SceneTestSession::acquire();
    let a = source_level(0);
    let b = source_level(1);
    let shared = script(
        [8, 8],
        2,
        1,
        &[a, b],
        &[
            Step::Reduce(request(a, b, ReduceKernel::AverageLinear)),
            fill_level(0),
        ],
    );
    let error = run(&shared).err().unwrap();
    assert!(
        matches!(shared.lock().unwrap().results.last(),Some(Err(LevelReducerError::UnstagedSource{target:TARGET,from,destination})) if *from==a && *destination==b)
    );
    assert!(matches!(error, FrameError::FeaturePreparation { .. }));
}
#[test]
fn planned_but_unstaged_source_is_rejected_after_an_earlier_submission() {
    let _s = worldrunner_render_scene::test_support::SceneTestSession::acquire();
    let a = source_level(0);
    let b = source_level(1);
    let shared = script([8, 8], 2, 1, &[a], &[fill_level(0)]);
    let mut rig = run(&shared).unwrap();
    {
        let mut s = shared.lock().unwrap();
        s.planned = vec![a, b];
        s.steps = vec![Step::Reduce(request(a, b, ReduceKernel::AverageLinear))];
    }
    let submitted = rig.context.submission().submitted_serial();
    let error = rig.render().err().unwrap();
    assert_eq!(rig.context.submission().submitted_serial(), submitted);
    assert!(
        matches!(shared.lock().unwrap().results.last(),Some(Err(LevelReducerError::UnstagedSource{target:TARGET,from,destination})) if *from==a && *destination==b)
    );
    assert!(matches!(error, FrameError::FeaturePreparation { .. }));
}
#[test]
fn source_of_an_earlier_frame_is_averaged_when_planned_as_a_read() {
    let _s = worldrunner_render_scene::test_support::SceneTestSession::acquire();
    let a = source_level(0);
    let b = source_level(1);
    let shared = script([8, 8], 2, 1, &[a], &[fill_level(0)]);
    let mut rig = run(&shared).unwrap();
    {
        let mut s = shared.lock().unwrap();
        s.reads = vec![a];
        s.planned = vec![b];
        s.steps = vec![Step::Reduce(request(a, b, ReduceKernel::AverageLinear))];
    }
    rig.render().unwrap();
    assert!(rig.renderer.game_targets().is_mip_written(TARGET, 0, 1));
    let texture = rig.renderer.game_targets().texture(TARGET).unwrap();
    let reduced = read_level(&rig, &texture, b);
    assert_linear_average(&filled(8, 8), &reduced, 8, 8);
}
#[test]
fn average_to_mip_zero_reports_the_destination_target() {
    let _s = worldrunner_render_scene::test_support::SceneTestSession::acquire();
    let level = source_level(0);
    let shared = script(
        [8, 8],
        1,
        1,
        &[level],
        &[Step::Reduce(request(
            level,
            level,
            ReduceKernel::AverageLinear,
        ))],
    );
    assert!(run(&shared).is_err());
    assert!(matches!(
        shared.lock().unwrap().results.last(),
        Some(Err(LevelReducerError::AverageMipZero { target: TARGET }))
    ));
}
#[test]
fn destination_format_error_reports_target_and_format_without_submission() {
    let _session = worldrunner_render_scene::test_support::SceneTestSession::acquire();
    let source = source_level(0);
    let destination = GameLevel { layer: 0, mip: 0 };
    let shared = script(
        [8, 8],
        2,
        1,
        &[source],
        &[
            Step::Fill(source),
            Step::Reduce(ReduceRequest {
                source_target: TARGET,
                source,
                destination_target: ALT_TARGET,
                destination,
                kernel: ReduceKernel::CopyLinear,
            }),
        ],
    );
    assert!(run(&shared).is_err());
    assert!(matches!(
        shared.lock().unwrap().results.last(),
        Some(Err(LevelReducerError::DestinationFormat {
            target: ALT_TARGET,
            format: wgpu::TextureFormat::Rgba8UnormSrgb
        }))
    ));
}

#[test]
fn srgb_source_error_reports_target_without_submission() {
    let _session = worldrunner_render_scene::test_support::SceneTestSession::acquire();
    let source = source_level(0);
    let destination = source_level(1);
    let shared = script(
        [8, 8],
        2,
        1,
        &[source, destination],
        &[Step::Reduce(ReduceRequest {
            source_target: ALT_TARGET,
            source,
            destination_target: TARGET,
            destination,
            kernel: ReduceKernel::AverageSrgb,
        })],
    );
    assert!(run(&shared).is_err());
    assert!(matches!(
        shared.lock().unwrap().results.last(),
        Some(Err(LevelReducerError::SrgbSource { target: ALT_TARGET }))
    ));
}

#[test]
fn destination_mip_outside_target_reports_level_without_submission() {
    let _session = worldrunner_render_scene::test_support::SceneTestSession::acquire();
    let source = source_level(0);
    let invalid = source_level(2);
    let shared = script(
        [8, 8],
        2,
        1,
        &[source],
        &[Step::Reduce(request(
            source,
            invalid,
            ReduceKernel::CopyLinear,
        ))],
    );
    assert!(run(&shared).is_err());
    assert!(matches!(
        shared.lock().unwrap().results.last(),
        Some(Err(LevelReducerError::LevelOutsideTarget { target: TARGET, level })) if *level == invalid
    ));
}

#[test]
fn destination_layer_outside_target_reports_level_without_submission() {
    let _session = worldrunner_render_scene::test_support::SceneTestSession::acquire();
    let source = source_level(0);
    let invalid = GameLevel { layer: 1, mip: 1 };
    let shared = script(
        [8, 8],
        2,
        1,
        &[source],
        &[Step::Reduce(request(
            source,
            invalid,
            ReduceKernel::CopyLinear,
        ))],
    );
    assert!(run(&shared).is_err());
    assert!(matches!(
        shared.lock().unwrap().results.last(),
        Some(Err(LevelReducerError::LevelOutsideTarget { target: TARGET, level })) if *level == invalid
    ));
}

#[test]
fn average_mip_order_error_reports_source_and_destination_without_submission() {
    let _session = worldrunner_render_scene::test_support::SceneTestSession::acquire();
    let source = source_level(0);
    let destination = source_level(2);
    let shared = script(
        [16, 16],
        3,
        1,
        &[source],
        &[
            Step::Fill(source),
            Step::Reduce(request(source, destination, ReduceKernel::AverageLinear)),
        ],
    );
    assert!(run(&shared).is_err());
    assert!(matches!(
        shared.lock().unwrap().results.last(),
        Some(Err(LevelReducerError::AverageMipOrder { target: TARGET, from: got_source, destination: got_destination }))
            if *got_source == source && *got_destination == destination
    ));
}

#[test]
fn extent_mismatch_error_reports_destination_target_without_submission() {
    let _session = worldrunner_render_scene::test_support::SceneTestSession::acquire();
    let source = source_level(0);
    let destination = source_level(1);
    let shared = script(
        [8, 8],
        2,
        1,
        &[source],
        &[
            Step::Fill(source),
            Step::Reduce(request(source, destination, ReduceKernel::CopyLinear)),
        ],
    );
    assert!(run(&shared).is_err());
    assert!(matches!(
        shared.lock().unwrap().results.last(),
        Some(Err(LevelReducerError::ExtentMismatch { target: TARGET }))
    ));
}

#[test]
fn never_written_and_unplanned_source_reports_missing_source() {
    let _session = worldrunner_render_scene::test_support::SceneTestSession::acquire();
    let source = source_level(0);
    let destination = destination_level(0);
    let shared = script(
        [8, 8],
        2,
        2,
        &[destination],
        &[Step::Reduce(request(
            source,
            destination,
            ReduceKernel::CopyLinear,
        ))],
    );
    let error = run(&shared).err().unwrap();
    assert!(
        matches!(shared.lock().unwrap().results.last(), Some(Err(LevelReducerError::MissingSource { target: TARGET, from: missing })) if *missing == source)
    );
    assert!(matches!(error, FrameError::FeaturePreparation { .. }));
}
