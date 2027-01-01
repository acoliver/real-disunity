//! A light draw the strip game keeps across frames records only while the light pass samples,
//! in that frame, the texture and range the draw binds. The game's light pass runs after Opaque
//! and samples the four targets the strip pass wrote before it; a kept draw that binds another
//! texture of the first target's format and extent is prepared again from the targets, and a
//! draw that cannot sample them is refused before anything records.
use super::fixture::{Rig, SIZE, quad_scene};
use super::strip::{LIGHT_AFTER, STRIP, Shared, StripGame, Substitute, knobs};
use std::sync::Arc;
use worldrunner_render_gpu::tolerance_test_support::{assert_code_within, encoded_steps};
use worldrunner_render_post::FrameError;
use worldrunner_render_scene::compositor::{GamePasses, SampledMatch};

/// The strip in clip space: from the middle of the screen to 80% of the way right, full height.
const RECT: [f32; 4] = [0.0, -1.0, 0.8, 1.0];
const BEHIND: f32 = 0.8;
/// The substitute's red, out of 1023: none, where the strip writes full red.
const SUBSTITUTE_RED: u32 = 0;

fn rig(substitute: Substitute) -> (Rig, Shared) {
    let knobs = knobs(RECT, BEHIND);
    {
        let mut knobs = knobs.lock().unwrap();
        knobs.light_after_opaque = true;
        knobs.substitute_red = Some(SUBSTITUTE_RED);
        knobs.substitute = substitute;
    }
    let game = Arc::new(StripGame {
        knobs: knobs.clone(),
    });
    let rig = Rig::new(&quad_scene(), SIZE, |settings| {
        settings.game_passes = GamePasses::new().with(game);
    });
    (rig, knobs)
}

/// Every pixel where only the strip is, which the light pass alone colours.
fn strip_alone(image: &[[u8; 4]]) -> Vec<[u8; 4]> {
    (14..=34)
        .flat_map(|row| (52..=55).map(move |column| Rig::pixel(image, column, row)))
        .collect()
}

/// The light pass's colour where the strip is, with the first target's red at `red` and the
/// second target's full green.
fn assert_lit(image: &[[u8; 4]], red: f64, context: &str) {
    for pixel in strip_alone(image) {
        assert_code_within(
            pixel[0],
            encoded_steps(red, true),
            0.0,
            &format!("{context} red"),
        );
        assert_code_within(
            pixel[1],
            encoded_steps(1.0, true),
            0.0,
            &format!("{context} green"),
        );
        assert_eq!(pixel[3], 255, "{context} alpha");
    }
}

#[test]
fn a_kept_light_draw_that_samples_the_frames_targets_records_again_without_preparing() {
    let _session = worldrunner_render_scene::test_support::SceneTestSession::acquire();
    let (mut rig, knobs) = rig(Substitute::Never);
    assert_lit(&rig.render().unwrap(), 1.0, "first frame");
    let after_first = knobs.lock().unwrap().stats.unwrap();
    for frame in 2..=3 {
        assert_lit(&rig.render().unwrap(), 1.0, &format!("frame {frame}"));
    }
    let knobs = knobs.lock().unwrap();
    assert_eq!(knobs.light_builds, 1, "the light draw was prepared once");
    assert_eq!(
        knobs.matches,
        vec![SampledMatch::Current; 2],
        "each later frame's light pass samples what the kept draw binds"
    );
    let stats = knobs.stats.unwrap();
    assert_eq!(stats.draws_prepared, after_first.draws_prepared);
    assert_eq!(stats.bind_groups_built, after_first.bind_groups_built);
    assert_eq!(knobs.counts.recorded, [STRIP, LIGHT_AFTER].repeat(3));
}

#[test]
fn a_kept_light_draw_of_another_backing_is_prepared_again_and_the_frame_reads_the_target() {
    let _session = worldrunner_render_scene::test_support::SceneTestSession::acquire();
    let (mut rig, knobs) = rig(Substitute::Never);
    assert_lit(&rig.render().unwrap(), 1.0, "first frame");
    knobs.lock().unwrap().substitute = Substitute::Kept;
    assert_lit(
        &rig.render().unwrap(),
        1.0,
        "after the kept draw is replaced",
    );
    {
        let knobs = knobs.lock().unwrap();
        assert_eq!(knobs.matches, vec![SampledMatch::Stale]);
        assert_eq!(
            knobs.light_builds, 3,
            "the first draw, the substitute and the draw prepared again"
        );
    }
    assert_lit(&rig.render().unwrap(), 1.0, "the frame after");
    let knobs = knobs.lock().unwrap();
    assert_eq!(
        knobs.matches,
        vec![SampledMatch::Stale, SampledMatch::Current]
    );
    assert_eq!(knobs.light_builds, 3, "the draw prepared again is kept");
    assert_eq!(knobs.counts.recorded, [STRIP, LIGHT_AFTER].repeat(3));
}

#[test]
fn an_unchecked_kept_draw_of_the_substitute_reads_the_substitutes_red() {
    let _session = worldrunner_render_scene::test_support::SceneTestSession::acquire();
    let (mut rig, knobs) = rig(Substitute::Never);
    assert_lit(&rig.render().unwrap(), 1.0, "first frame");
    knobs.lock().unwrap().substitute = Substitute::KeptUnchecked;
    // The substitute matches the target in everything the draw and the pass check, so only the
    // sampled-read check tells them apart: recorded without it, the frame reads its red.
    assert_lit(
        &rig.render().unwrap(),
        f64::from(SUBSTITUTE_RED) / 1023.0,
        "the substitute",
    );
    assert!(knobs.lock().unwrap().matches.is_empty(), "nothing asked");
}

#[test]
fn a_light_draw_that_cannot_sample_the_targets_is_refused_before_anything_records() {
    let _session = worldrunner_render_scene::test_support::SceneTestSession::acquire();
    let (mut rig, knobs) = rig(Substitute::Always);
    let submitted = rig.context.submission().submitted_serial();
    let error = rig.render().unwrap_err();
    let FrameError::FeaturePreparation { feature, reason } = error else {
        panic!("expected a refusal by name, got {error:?}");
    };
    assert_eq!(feature, "light");
    assert!(
        reason.contains("Game(strip/lighting-after-opaque)"),
        "names the pass: {reason}"
    );
    assert!(
        reason.contains("another texture or range than the frame resolved"),
        "says why: {reason}"
    );
    let knobs = knobs.lock().unwrap();
    assert!(knobs.counts.recorded.is_empty(), "nothing recorded");
    assert_eq!(
        rig.context.submission().submitted_serial(),
        submitted,
        "nothing submitted"
    );
}
