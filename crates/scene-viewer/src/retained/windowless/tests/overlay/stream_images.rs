use super::*;
use glam::UVec2;
use std::{fs::File, num::NonZeroU64, time::Duration};
use worldrunner_render_scene::simulation::UiOverlay;
use worldrunner_texture::video::{VideoFrame, VideoPlayer};
use worldrunner_world_simulation::ui::{
    FontBook, UiLimits, UiStreamFrame, UiStreamFrameKey, UiStreamImageId,
    draw_list::{UiDrawLimits, UiDrawList, UiImageOptions, UiOrder, UiRect},
    presentation::UiLayers,
    presentation::UiPresentation,
};

fn stream_frame(frame: &VideoFrame, id: UiStreamImageId, revision: u64) -> UiStreamFrame {
    UiStreamFrame::new(
        UiStreamFrameKey {
            id,
            revision: NonZeroU64::new(revision).unwrap(),
        },
        UVec2::new(frame.width, frame.height),
        [frame.y.clone(), frame.u.clone(), frame.v.clone()],
    )
    .unwrap()
}

fn overlay(frame: &UiStreamFrame) -> UiOverlay {
    let fonts = FontBook::new(UiLimits::default()).unwrap();
    let mut draws = UiDrawList::new(
        UVec2::new(64, 64),
        &fonts,
        UiOrder::default(),
        UiDrawLimits::default(),
    )
    .unwrap();
    draws
        .image(
            frame,
            UiRect::new(8., 8., 48., 32.),
            UiImageOptions {
                gamma: 1.7,
                ..Default::default()
            },
        )
        .unwrap();
    UiOverlay::from_presentation(
        &draws.finish().unwrap(),
        &std::collections::BTreeMap::default(),
        &UiLayers::default(),
    )
    .unwrap()
}

fn clear_overlay() -> UiOverlay {
    UiOverlay::from_presentation(
        &UiPresentation::default(),
        &std::collections::BTreeMap::default(),
        &UiLayers::default(),
    )
    .unwrap()
}

fn frame_at(video: &mut VideoPlayer, index: u64) -> UiStreamFrame {
    video.wait_for_next_frame().unwrap();
    video
        .update(Duration::from_nanos(index * 1_001_000_000_000 / 30_000))
        .unwrap();
    stream_frame(
        video.current_frame().unwrap(),
        UiStreamImageId(41),
        video.frame_revision(),
    )
}

/// The player is returned so that it stays open while its frames are drawn.
fn decoded_frames() -> (VideoPlayer, UiStreamFrame, UiStreamFrame) {
    let mut video = VideoPlayer::open(
        File::open(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../texture/tests/data/testsrc2-96x64.ivf"
        ))
        .unwrap(),
    )
    .unwrap();
    video.play().unwrap();
    let first = frame_at(&mut video, 0);
    let later = frame_at(&mut video, 40);
    (video, first, later)
}

#[test]
fn decoded_stream_capture_survives_queued_frame_resize_and_clear() {
    let _session = worldrunner_render_scene::test_support::SceneTestSession::acquire();
    let (_video, a, b) = decoded_frames();
    assert_ne!(a.key().revision, b.key().revision);

    let mut driver = Driver::default();
    let events = driver.events.clone();
    let mut run = overlay_host().windowless(&mut driver, None).unwrap();
    let baseline = capture(&mut run, &events).1;
    run.host_mut()
        .apply(RetainedUpdate::Ui(std::sync::Arc::new(overlay(&a))))
        .unwrap();
    let generation_a = run.host().accepted_generation();
    let request_a = run.host_mut().request_capture(generation_a).unwrap();
    run.host_mut()
        .apply(RetainedUpdate::Ui(std::sync::Arc::new(overlay(&b))))
        .unwrap();
    let mut watchdog = CaptureWatchdog::new(&run, "queued stream frame capture A".into());
    let image_a = loop {
        run.frame_settled().unwrap();
        run.poll().unwrap();
        let image = events.borrow().iter().find_map(|event| match event {
            RetainedEvent::Capture {
                id,
                generation,
                outcome: RetainedCaptureOutcome::Completed { image, .. },
                ..
            } if *id == request_a => {
                assert_eq!(*generation, generation_a);
                Some(image.clone())
            }
            _ => None,
        });
        watchdog.check(&run, image.is_some());
        if let Some(image) = image {
            break image;
        }
        std::thread::yield_now();
    };
    assert_ne!(image_a, baseline);
    let image_b = capture(&mut run, &events).1;
    assert_ne!(image_a, image_b);

    run.resize([96, 64]).unwrap();
    run.host_mut()
        .apply(RetainedUpdate::Ui(std::sync::Arc::new(clear_overlay())))
        .unwrap();
    let resized_baseline = capture(&mut run, &events).1;
    run.host_mut()
        .apply(RetainedUpdate::Ui(std::sync::Arc::new(overlay(&b))))
        .unwrap();
    let resized = capture(&mut run, &events).1;
    assert_eq!([resized.viewport.width, resized.viewport.height], [96, 64]);
    assert_ne!(pixel(&resized, 24, 24), pixel(&resized_baseline, 24, 24));
    assert_eq!(pixel(&resized, 72, 48), pixel(&resized_baseline, 72, 48));

    run.host_mut()
        .apply(RetainedUpdate::Ui(std::sync::Arc::new(clear_overlay())))
        .unwrap();
    let cleared = capture(&mut run, &events).1;
    assert_eq!(cleared, resized_baseline);
    run.shutdown().unwrap();
}
