//! What a terrain frame costs: the commands it records, and the objects the program runtime
//! builds for it.
//!
//! Issue 450 requires that frame cost does not rise. A frame records `2 + 4C` commands for C
//! resident chunks (`3 + 4C` under a shadow map): one pipeline, the material group, the shadow
//! group when there is one, and per chunk two vertex buffers, one index buffer and one draw. The
//! runtime path is held to that arithmetic and to a steady state that builds no pipeline,
//! module, bind group or set.

use super::capture_tests::{
    Rig, Source, Target, prepass::pipelines as prepass_pipelines, render, render_depth, scenes,
    streaming::settle,
};
use crate::dynamic::capture_tests::{CONFIGS, build, context};
use crate::object::cost_tests::Counted;
use std::ops::Range;
use worldrunner_render_program::runtime::PassCommands;

/// Counts the commands the runtime path issues, by kind.
#[derive(Default)]
struct Recorded(Counted);

impl PassCommands for Recorded {
    fn set_pipeline(&mut self, _: &wgpu::RenderPipeline) {
        self.0.pipelines += 1;
    }
    fn set_bind_group(&mut self, _: u32, _: &wgpu::BindGroup, _: &[u32]) {
        self.0.groups += 1;
    }
    fn set_vertex_buffer(&mut self, _: u32, _: &wgpu::Buffer) {
        self.0.vertex_buffers += 1;
    }
    fn set_index_buffer(&mut self, _: &wgpu::Buffer, _: wgpu::IndexFormat) {
        self.0.index_buffers += 1;
    }
    fn draw(&mut self, _: Range<u32>, _: Range<u32>) {
        self.0.draws += 1;
    }
    fn draw_indexed(&mut self, _: Range<u32>, _: i32, _: Range<u32>) {
        self.0.draws += 1;
    }
    fn draw_indexed_indirect(&mut self, _: &wgpu::Buffer, _: u64) {
        self.0.draws += 1;
    }
}

#[test]
fn the_runtime_path_records_two_plus_four_per_chunk_commands() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = context();
    let built = build(context.device(), &CONFIGS[2]);
    let frame = scenes::frame(scenes::pose());
    let rig = Rig::new(
        &context,
        &built.pipelines,
        &scenes::streamed(9),
        (Source::Plain, frame),
    );
    settle(&context, &rig.gpu, &frame, 6);
    let selected = rig.selected(&built.pipelines);
    let mut recorded = Recorded::default();
    let (drawn, bound) = rig.gpu.draw_terrain_runtime(&mut recorded, &selected, None);
    assert!(bound && drawn.calls > 1, "{} chunks", drawn.calls);
    let counted = recorded.0;
    let chunks = u32::try_from(drawn.calls).unwrap();
    assert_eq!(counted.total(), 2 + 4 * chunks);
    assert_eq!(
        (counted.pipelines, counted.groups),
        (1, 1),
        "one pipeline and the material group, once per pass"
    );
    assert_eq!(
        (counted.vertex_buffers, counted.index_buffers, counted.draws),
        (2 * chunks, chunks, chunks)
    );
}

/// Frames after the first build nothing on the program runtime: the first frame prepares the
/// terrain's pipeline and sets, and a steady state adds no pipeline, shader module, bind group,
/// prepared set or draw.
#[test]
fn steady_state_terrain_frames_build_no_pipelines_bind_groups_or_buffers() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = context();
    let built = build(context.device(), &CONFIGS[2]);
    let frame = scenes::frame(scenes::pose());
    let rig = Rig::new(
        &context,
        &built.pipelines,
        &scenes::plain(),
        (Source::Plain, frame),
    );
    let target = Target {
        formats: &built.formats,
        samples: 1,
    };
    let draw = || {
        render(
            &context,
            target,
            |_| {},
            |pass| {
                rig.gpu.draw_color(pass, &built.pipelines, None).unwrap();
            },
        );
    };
    let before = built.pipelines.terrain_runtime_stats();
    draw();
    let first = built.pipelines.terrain_runtime_stats();
    assert!(
        first.pipelines_built > before.pipelines_built,
        "the first terrain frame builds its pipeline on the program runtime: {first:?}"
    );
    for _ in 0..4 {
        draw();
    }
    assert_eq!(
        built.pipelines.terrain_runtime_stats(),
        first,
        "steady-state frames build nothing"
    );
    println!(
        "TERRAIN-COST steady_state before={before:?} after_first={first:?} after_four_more=unchanged"
    );
}

/// A streaming frame on the runtime records `2 + 4C` commands for its C chunks, and while the
/// same chunks stay resident it builds nothing on the runtime.
#[test]
fn a_streaming_frame_records_commands_for_each_chunk_and_builds_nothing_after_the_first() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = context();
    let built = build(context.device(), &CONFIGS[2]);
    let frame = scenes::frame(scenes::pose());
    let rig = Rig::new(
        &context,
        &built.pipelines,
        &scenes::streamed(9),
        (Source::Plain, frame),
    );
    settle(&context, &rig.gpu, &frame, 6);
    let selected = rig.selected(&built.pipelines);
    let mut first = Recorded::default();
    let (runtime, bound) = rig.gpu.draw_terrain_runtime(&mut first, &selected, None);
    assert!(bound && runtime.calls > 1);
    assert_eq!(
        first.0.total(),
        2 + 4 * u32::try_from(runtime.calls).unwrap()
    );
    let built_by_first_frame = built.pipelines.terrain_runtime_stats();
    assert!(built_by_first_frame.pipelines_built > 0);
    assert!(built_by_first_frame.sets_prepared > 0);
    for _ in 0..3 {
        let mut again = Recorded::default();
        rig.gpu.draw_terrain_runtime(&mut again, &selected, None);
        assert_eq!(again.0, first.0);
    }
    assert_eq!(
        built.pipelines.terrain_runtime_stats(),
        built_by_first_frame,
        "frames over the same chunks build nothing on the runtime"
    );
    println!(
        "TERRAIN-COST chunks={} commands={} first_frame={built_by_first_frame:?}",
        runtime.calls,
        first.0.total()
    );
}

/// A second scene on the same pipelines finds the first scene's compiled pipeline.
#[test]
fn a_second_scene_shares_the_compiled_pipeline() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = context();
    let built = build(context.device(), &CONFIGS[2]);
    let frame = scenes::frame(scenes::pose());
    let target = Target {
        formats: &built.formats,
        samples: 1,
    };
    let draw = |rig: &Rig<'_>| {
        render(
            &context,
            target,
            |_| {},
            |pass| {
                rig.gpu.draw_color(pass, &built.pipelines, None).unwrap();
            },
        );
    };
    let first = Rig::new(
        &context,
        &built.pipelines,
        &scenes::plain(),
        (Source::Plain, frame),
    );
    draw(&first);
    let after_first = built.pipelines.terrain_runtime_stats();
    let second = Rig::new(
        &context,
        &built.pipelines,
        &scenes::plain(),
        (Source::Plain, frame),
    );
    draw(&second);
    let after_second = built.pipelines.terrain_runtime_stats();
    assert_eq!(after_second.pipelines_built, after_first.pipelines_built);
    assert_eq!(after_second.modules_built, after_first.modules_built);
    assert_eq!(
        after_second.sets_prepared,
        after_first.sets_prepared + 1,
        "each scene prepares its own material set"
    );
}

/// The metadata prepass prepares its pipeline before the pass opens, so the pass builds nothing,
/// and frames after the first build nothing either, for both outputs and all depth modes the
/// prepass is drawn in.
#[test]
fn the_prepass_prepares_before_its_pass_and_steady_state_frames_build_nothing() {
    use crate::renderer::depth::DepthMode;
    use crate::scene_metadata::MetadataOutput;
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = context();
    let frame = scenes::frame(scenes::pose());
    for (name, output) in [
        ("normal", MetadataOutput::Normal),
        ("merged", MetadataOutput::Merged),
    ] {
        for mode in [DepthMode::Independent, DepthMode::Shared] {
            let (built, group, formats) = prepass_pipelines(&context, &frame, output);
            let rig = Rig::new(&context, &built, &scenes::plain(), (Source::Plain, frame));
            let prepass = built.for_depth(mode);
            let before = prepass.terrain_runtime_stats();
            rig.gpu.prepare_terrain(&prepass, &frame).unwrap();
            let prepared = prepass.terrain_runtime_stats();
            assert!(
                prepared.pipelines_built > before.pipelines_built,
                "{name}: preparing builds the prepass pipeline: {prepared:?}"
            );
            let target = Target {
                formats: &formats,
                samples: 1,
            };
            let draw = || {
                render_depth(
                    &context,
                    target,
                    (mode, None),
                    |_| {},
                    |pass| {
                        rig.gpu.draw_prepass(pass, &prepass, &group).unwrap();
                    },
                );
            };
            draw();
            assert_eq!(
                prepass.terrain_runtime_stats(),
                prepared,
                "{name} {mode:?}: the pass found everything prepared"
            );
            for _ in 0..4 {
                rig.gpu.prepare_terrain(&prepass, &frame).unwrap();
                draw();
            }
            assert_eq!(
                prepass.terrain_runtime_stats(),
                prepared,
                "{name} {mode:?}: steady-state prepass frames build nothing"
            );
            println!(
                "TERRAIN-COST prepass output={name} depth={mode:?} before={before:?} after_prepare={prepared:?} after_five_frames=unchanged"
            );
        }
    }
}

/// A term replay prepares before its pass opens, and a capture that replays again with the same
/// pipelines builds nothing. Pipelines made for one replay and dropped do not accumulate in the
/// terrain's caches.
#[test]
fn term_replays_prepare_before_the_pass_build_nothing_in_steady_state_and_leave_no_residue() {
    use crate::compositor::terms::{CaptureTerm, ReplayGroups, TermCapture, pipelines_for};
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = context();
    let device = context.device();
    let frame = scenes::frame(scenes::pose());
    let seed = pipelines_for(device, CaptureTerm::Albedo, None, None);
    let rig = Rig::new(&context, &seed, &scenes::plain(), (Source::Plain, frame));
    let replay = |capture: &TermCapture, pipelines: &crate::renderer::ScenePipelines| {
        let mut encoder = context.submission().begin(device).unwrap();
        let groups = ReplayGroups {
            shadow: None,
            screen: None,
        };
        capture
            .replay(&mut encoder, &rig.gpu, pipelines, groups)
            .unwrap();
        encoder.finish().submit().unwrap().index().unwrap();
    };
    let capture = TermCapture::new(
        device,
        context.submission().census(),
        [crate::dynamic::capture_tests::SIZE; 2],
        CaptureTerm::Albedo,
    )
    .unwrap();
    let pipelines = pipelines_for(device, CaptureTerm::Albedo, None, None);
    let before = pipelines.terrain_runtime_stats();
    replay(&capture, &pipelines);
    let first = pipelines.terrain_runtime_stats();
    assert!(first.pipelines_built > before.pipelines_built, "{first:?}");
    for _ in 0..4 {
        replay(&capture, &pipelines);
    }
    assert_eq!(pipelines.terrain_runtime_stats(), first);
    drop(pipelines);
    for term in [
        CaptureTerm::DirectDiffuse,
        CaptureTerm::SunSpecular,
        CaptureTerm::Albedo,
        CaptureTerm::AmbientDiffuse,
        CaptureTerm::SunVisibility,
    ] {
        let fresh = pipelines_for(device, term, None, None);
        replay(&capture, &fresh);
    }
    let (pipelines_kept, sets_kept) = rig.gpu.kept_terrain();
    assert!(
        pipelines_kept <= 2 && sets_kept <= 2,
        "replays of dropped pipelines left {pipelines_kept} pipelines and {sets_kept} sets"
    );
    println!(
        "TERRAIN-COST term_replay first={first:?} after_four_more=unchanged kept_after_five_fresh_replays=({pipelines_kept}, {sets_kept})"
    );
}

#[test]
fn one_terrain_prepares_material_sets_in_each_pipeline_context() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = context();
    let first = build(context.device(), &CONFIGS[2]);
    let second = build(context.device(), &CONFIGS[2]);
    let rig = Rig::new(
        &context,
        &first.pipelines,
        &scenes::plain(),
        (Source::Plain, scenes::frame(scenes::pose())),
    );
    let draw = |pipelines: &crate::renderer::ScenePipelines| {
        render(
            &context,
            Target {
                formats: &first.formats,
                samples: 1,
            },
            |_| {},
            |pass| {
                rig.gpu.draw_color(pass, pipelines, None).unwrap();
            },
        )
    };
    let expected = draw(&first.pipelines);
    assert_eq!(draw(&second.pipelines), expected);
    let stats = [&first.pipelines, &second.pipelines].map(|pipelines| {
        let stats = pipelines.terrain_runtime_stats();
        assert_eq!(stats.sets_prepared, 1);
        stats
    });
    for pipelines in [&first.pipelines, &second.pipelines] {
        assert_eq!(draw(pipelines), expected);
    }
    assert_eq!(first.pipelines.terrain_runtime_stats(), stats[0]);
    assert_eq!(second.pipelines.terrain_runtime_stats(), stats[1]);
}

/// The shadow caster prepares its pipelines before the passes open, one set for each cascade's
/// light frame and one pipeline for all of them, records `2 + 4C` commands in every cascade
/// that selects chunks, and builds nothing in the frames after.
#[test]
fn the_shadow_caster_prepares_before_its_passes_records_two_plus_four_per_chunk_commands_and_builds_nothing_in_steady_state()
 {
    use super::capture_tests::caster::{BIAS, Casting, render_map};
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = context();
    let built = build(context.device(), &CONFIGS[2]);
    let frame = scenes::frame(scenes::pose());
    let rig = Rig::new(
        &context,
        &built.pipelines,
        &scenes::streamed(9),
        (Source::Plain, frame),
    );
    settle(&context, &rig.gpu, &frame, 6);
    let casting = Casting::new(&context, &built.pipelines, &frame, BIAS);
    let before = built.pipelines.terrain_runtime_stats();
    casting.caster.pipeline().unwrap();
    let prepared = built.pipelines.terrain_runtime_stats();
    assert_eq!(prepared.pipelines_built, before.pipelines_built + 1);
    assert_eq!(
        prepared.sets_prepared, before.sets_prepared,
        "the cascades lend their light frames; the caster prepares no set"
    );
    let mut drawn_chunks = 0;
    for index in 0..4 {
        let pipeline = casting.caster.pipeline().unwrap();
        let mut recorded = Recorded::default();
        let drawn = rig.gpu.draw_terrain_depth(
            &mut recorded,
            &pipeline,
            &casting.frames[index].1,
            crate::draw::ShadowCascade {
                index: u32::try_from(index).unwrap(),
                matrix: casting.matrices[index],
            },
        );
        if drawn.calls > 0 {
            assert_eq!(
                recorded.0.total(),
                2 + 4 * u32::try_from(drawn.calls).unwrap(),
                "cascade {index}"
            );
        } else {
            assert_eq!(recorded.0, Counted::default(), "cascade {index}");
        }
        drawn_chunks += drawn.calls;
    }
    assert!(drawn_chunks > 0);
    for _ in 0..5 {
        for index in 0..4 {
            let pipeline = casting.caster.pipeline().unwrap();
            render_map(&context, |pass| {
                rig.gpu.draw_terrain_depth(
                    pass,
                    &pipeline,
                    &casting.frames[index].1,
                    crate::draw::ShadowCascade {
                        index: u32::try_from(index).unwrap(),
                        matrix: casting.matrices[index],
                    },
                );
            });
        }
    }
    assert_eq!(
        built.pipelines.terrain_runtime_stats(),
        prepared,
        "steady-state shadow passes build nothing"
    );
    println!(
        "TERRAIN-COST shadow_caster chunks_over_four_cascades={drawn_chunks} before={before:?} after_prepare={prepared:?} after_twenty_cascade_passes=unchanged"
    );
}
