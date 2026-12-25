use super::{
    ALBEDO, FRAME_CLEAR, Fixture, FrameWriters, clear_pixel, frame_fixture, frame_rgb, view,
};

#[test]
fn shadowed_frame_uses_updated_clear_colour() {
    let _session = crate::test_support::SceneTestSession::acquire();
    for capture in [false, true] {
        let mut fixture = Fixture::new(false);
        let baseline = Fixture::new(false).output_frame(&view(), capture);
        let initial = fixture.output_frame(&view(), capture);
        let first = clear_pixel(FRAME_CLEAR);
        assert_clear_background(&initial, &baseline, first, capture);

        let replacement = wgpu::Color {
            r: 0.3712,
            g: 0.2086,
            b: 0.5906,
            a: 1.0,
        };
        fixture.scheduler.set_clear_color(replacement).unwrap();
        let changed = fixture.output_frame(&view(), capture);
        let mut replacement_baseline = Fixture::new(false);
        replacement_baseline
            .scheduler
            .set_clear_color(replacement)
            .unwrap();
        let expected_background = replacement_baseline.output_frame(&view(), capture);
        assert_clear_background(
            &changed,
            &expected_background,
            clear_pixel(replacement),
            capture,
        );
        assert_ne!(
            changed, initial,
            "updated clear colour must change the shadowed frame"
        );
    }
}

#[test]
fn empty_frame_writer_preserves_the_lit_clear_colour() {
    let _session = crate::test_support::SceneTestSession::acquire();
    for capture in [false, true] {
        let baseline = Fixture::new(false).output_frame(&view(), capture);
        let mut fixture = frame_fixture(FrameWriters::Empty);
        let image = fixture.output_frame(&view(), capture);
        assert_eq!(image, baseline);
        assert_clear_background(&image, &baseline, clear_pixel(FRAME_CLEAR), capture);
    }
}

#[test]
fn frame_colour_writer_preserves_lighting_and_fills_undrawn_texels() {
    let _session = crate::test_support::SceneTestSession::acquire();
    for capture in [false, true] {
        let mut fixture = frame_fixture(FrameWriters::TargetThenFrame);
        let mut baseline_fixture = Fixture::new(false);
        let image = fixture.output_frame(&view(), capture);
        let (albedo, width) = fixture.frame(&view(), capture);
        let baseline = baseline_fixture.output_frame(&view(), capture);
        baseline_fixture.frame(&view(), capture);
        let clear = clear_pixel(FRAME_CLEAR);
        let game_color = frame_rgb([204, 51, 179]);
        let mut game_color_count = 0;
        let mut lighting_count = 0;
        let mut later_pass_count = 0;
        for (index, (&actual, &base)) in image.iter().zip(&baseline).enumerate() {
            if albedo[index] == ALBEDO {
                assert_eq!(actual, base, "lighting texel {index}");
                lighting_count += 1;
            } else if base == clear {
                assert_eq!(actual, game_color, "game colour texel {index}");
                game_color_count += 1;
            } else {
                assert_eq!(actual, base, "later route pass texel {index}");
                later_pass_count += 1;
            }
        }
        assert!(game_color_count > 0, "no game-colour texels compared");
        assert!(lighting_count > 0, "no lighting texels compared");
        assert!(later_pass_count > 0, "no later-pass texels compared");
        eprintln!(
            "capture={capture}: game={game_color_count}, lighting={lighting_count}, later={later_pass_count}"
        );
        assert!(width > 0);
    }
}

fn assert_clear_background(
    image: &[[u8; 4]],
    baseline: &[[u8; 4]],
    expected: [u8; 4],
    capture: bool,
) {
    let mut count = 0;
    for (&actual, &base) in image.iter().zip(baseline) {
        if base == expected {
            assert_eq!(actual, expected);
            count += 1;
        }
    }
    assert!(count > 0, "no background texels compared");
    eprintln!("capture={capture}: background={count}");
}
