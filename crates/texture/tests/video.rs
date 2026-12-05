use std::{io::Cursor, time::Duration};

use worldrunner_texture::video::{VideoEvent, VideoPlayer};

const FIXTURE: &[u8] = include_bytes!("data/testsrc2-96x64.ivf");

fn player() -> VideoPlayer {
    VideoPlayer::open(Cursor::new(FIXTURE.to_vec())).expect("valid fixture")
}

#[test]
fn opens_caller_stream_and_reports_header_metadata() {
    let video = player();
    assert_eq!((video.width(), video.height()), (96, 64));
    assert_eq!(video.frame_count(), 30);
    assert_eq!(video.duration(), Duration::from_millis(1_001));
}

#[test]
fn starts_on_first_visible_frame_and_revision_tracks_picture_changes() {
    let mut video = player();
    video.play().unwrap();
    video.wait_for_next_frame().unwrap();
    video.update(Duration::from_secs(5)).unwrap();
    let first = video.current_frame().expect("first image");
    assert_eq!(first.index, 0);
    let first_y = first.y.clone();
    let revision = video.frame_revision();
    video.update(Duration::from_secs(5)).unwrap();
    assert_eq!(video.frame_revision(), revision);
    video.wait_for_next_frame().unwrap();
    video
        .update(Duration::from_secs(5) + Duration::from_millis(40))
        .unwrap();
    assert_eq!(video.current_frame().unwrap().index, 1);
    assert_ne!(video.frame_revision(), revision);
    assert_ne!(*first_y, *video.current_frame().unwrap().y);
}

#[test]
fn stop_keeps_picture_and_play_rewinds_same_source() {
    let mut video = player();
    video.play().unwrap();
    video.wait_for_next_frame().unwrap();
    video.update(Duration::ZERO).unwrap();
    let original = video.current_frame().unwrap().y.clone();
    video.stop();
    assert_eq!(
        video.current_frame().unwrap().y.as_slice(),
        original.as_slice()
    );
    video.play().unwrap();
    video.wait_for_next_frame().unwrap();
    video.update(Duration::from_secs(1)).unwrap();
    assert_eq!(video.current_frame().unwrap().index, 0);
    assert_eq!(
        video.current_frame().unwrap().y.as_slice(),
        original.as_slice()
    );
}

#[test]
fn play_is_idempotent_and_pause_freezes_display_position() {
    let mut video = player();
    video.play().unwrap();
    video.play().unwrap();
    video.wait_for_next_frame().unwrap();
    video.update(Duration::ZERO).unwrap();
    video.pause(Duration::ZERO);
    video.update(Duration::from_secs(1)).unwrap();
    assert_eq!(video.current_frame().unwrap().index, 0);
    video.play().unwrap();
    video.update(Duration::from_secs(1)).unwrap();
    for _ in 0..10 {
        video.wait_for_next_frame().unwrap();
    }
    video
        .update(Duration::from_secs(1) + Duration::from_millis(100))
        .unwrap();
    assert_eq!(video.current_frame().unwrap().index, 2);
}

#[test]
fn ended_is_once_after_last_frame_interval() {
    let mut video = player();
    video.play().unwrap();
    for _ in 0..31 {
        video.wait_for_next_frame().unwrap();
    }
    video.update(Duration::from_secs(10)).unwrap();
    let event = video.update(Duration::from_secs(12)).unwrap();
    assert_eq!(event, Some(VideoEvent::Ended));
    assert_eq!(video.update(Duration::from_secs(13)).unwrap(), None);
}
