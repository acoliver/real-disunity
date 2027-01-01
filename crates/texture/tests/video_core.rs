use std::{
    io::Cursor,
    num::NonZeroU32,
    sync::{Arc, Mutex, Weak},
    time::Duration,
};

use worldrunner_texture::video::{
    Decoded, DecoderError, FramePixels, FrameRate, VideoCore, VideoDecoder, VideoError, VideoEvent,
    VideoInfo, VideoPlayer, Vp8Decoder,
};

const FIXTURE: &[u8] = include_bytes!("data/testsrc2-96x64.ivf");

type Log<T> = Arc<Mutex<Vec<T>>>;

/// Ten indices per second, with new pictures only at the listed indices.
struct Fake {
    pictures: Vec<u64>,
    end: u64,
    fail_at: Option<u64>,
    hints: bool,
    rgba: bool,
    stuck_at: Option<u64>,
    asked: Log<u64>,
    planes: Log<Weak<Vec<u8>>>,
}

impl Fake {
    fn new(pictures: impl IntoIterator<Item = u64>, end: u64) -> Self {
        Self {
            pictures: pictures.into_iter().collect(),
            end,
            fail_at: None,
            hints: true,
            rgba: false,
            stuck_at: None,
            asked: Log::default(),
            planes: Log::default(),
        }
    }

    fn plane(&self, value: u8) -> Arc<Vec<u8>> {
        let plane = Arc::new(vec![value]);
        self.planes.lock().unwrap().push(Arc::downgrade(&plane));
        plane
    }
}

impl VideoDecoder for Fake {
    fn info(&self) -> VideoInfo {
        VideoInfo {
            size: [1, 1],
            rate: FrameRate {
                numerator: NonZeroU32::new(10).unwrap(),
                denominator: NonZeroU32::MIN,
            },
            frame_count: Some(1),
        }
    }

    fn frame(&mut self, index: u64) -> Result<Decoded, DecoderError> {
        self.asked.lock().unwrap().push(index);
        if self.fail_at == Some(index) {
            return Err("broken sector".into());
        }
        if self.stuck_at == Some(index) {
            return Ok(Decoded::Unchanged { next: Some(index) });
        }
        if index >= self.end {
            return Ok(Decoded::End);
        }
        let next = self.hints.then(|| {
            let later = self.pictures.iter().find(|&&picture| picture > index);
            later.copied().unwrap_or(self.end)
        });
        if !self.pictures.contains(&index) {
            return Ok(Decoded::Unchanged { next });
        }
        let value = u8::try_from(index).unwrap();
        if self.rgba {
            let pixels = FramePixels::Rgba8(self.plane(value));
            return Ok(Decoded::Frame { pixels, next });
        }
        let pixels = FramePixels::Yuv420([self.plane(value), self.plane(value), self.plane(value)]);
        Ok(Decoded::Frame { pixels, next })
    }

    fn rewind(&mut self) -> Result<(), DecoderError> {
        Ok(())
    }
}

fn started(decoder: impl VideoDecoder + 'static) -> VideoCore {
    let mut core = VideoCore::new(Box::new(decoder));
    core.start().unwrap();
    core
}

fn wait(core: &mut VideoCore, messages: usize) {
    for _ in 0..messages {
        core.wait_for_next_frame().unwrap();
    }
}

fn at(millis: u64) -> Duration {
    Duration::from_millis(millis)
}

fn shown(core: &VideoCore) -> (u32, u64) {
    let frame = core.current_frame().expect("a picture is shown");
    (frame.index, frame.tick)
}

#[test]
fn sparse_pictures_show_at_their_own_index() {
    let fake = Fake::new([0, 5, 9], 12);
    let asked = Arc::clone(&fake.asked);
    let mut core = started(fake);
    wait(&mut core, 4);
    assert_eq!(*asked.lock().unwrap(), [0, 5, 9, 12]);
    for (millis, expected) in [(0, (0, 0)), (499, (0, 0)), (500, (1, 5)), (900, (2, 9))] {
        core.update(at(millis)).unwrap();
        assert_eq!(shown(&core), expected, "at {millis} ms");
    }
    assert_eq!(core.revision(), 3);
}

#[test]
fn unchanged_indices_are_not_queued() {
    let mut fake = Fake::new([0, 5, 9], 12);
    fake.hints = false;
    let mut core = started(fake);
    wait(&mut core, 3);
    core.update(at(900)).unwrap();
    assert_eq!(shown(&core), (2, 9));
}

#[test]
fn latest_due_picture_wins_and_an_earlier_position_keeps_it() {
    let mut core = started(Fake::new(0..10, 10));
    wait(&mut core, 8);
    core.update(at(650)).unwrap();
    assert_eq!(shown(&core), (6, 6));
    core.update(at(200)).unwrap();
    assert_eq!(shown(&core), (6, 6));
    assert_eq!(core.revision(), 1);
}

#[test]
fn end_is_reported_once_and_no_picture_follows() {
    let mut core = started(Fake::new([0, 1], 3));
    wait(&mut core, 3);
    assert_eq!(core.update(at(299)).unwrap(), None);
    assert_eq!(core.update(at(300)).unwrap(), Some(VideoEvent::Ended));
    assert_eq!(core.update(at(10_000)).unwrap(), None);
    assert_eq!(shown(&core), (1, 1));
    assert_eq!(core.revision(), 1);
}

#[test]
fn decoder_error_is_a_failure_and_the_last_picture_stays() {
    let mut fake = Fake::new(0..10, 10);
    fake.fail_at = Some(3);
    let mut core = started(fake);
    wait(&mut core, 3);
    let failure = core.wait_for_next_frame().unwrap_err();
    assert!(
        matches!(failure, VideoError::Decoder(ref cause) if cause.to_string() == "broken sector"),
        "{failure:?}"
    );
    for _ in 0..2 {
        assert_eq!(core.update(at(10_000)).unwrap(), None);
        assert_eq!(shown(&core), (2, 2));
    }
}

#[test]
fn stop_keeps_the_picture_and_start_counts_from_zero() {
    let mut core = started(Fake::new([0, 1, 2], 3));
    wait(&mut core, 2);
    core.update(at(100)).unwrap();
    core.stop();
    assert_eq!(shown(&core), (1, 1));
    core.start().unwrap();
    wait(&mut core, 1);
    core.update(Duration::ZERO).unwrap();
    assert_eq!(shown(&core), (0, 0));
    assert_eq!(core.revision(), 2);
}

#[test]
fn dropping_the_core_releases_every_plane() {
    let fake = Fake::new(0..20, 20);
    let planes = Arc::clone(&fake.planes);
    let mut core = started(fake);
    wait(&mut core, 2);
    core.update(Duration::ZERO).unwrap();
    let held = core.current_frame().unwrap().pixels.clone();
    core.stop();
    core.start().unwrap();
    wait(&mut core, 1);
    drop(core);
    drop(held);
    let planes = planes.lock().unwrap();
    assert!(!planes.is_empty());
    assert!(planes.iter().all(|plane| plane.upgrade().is_none()));
}

#[test]
fn dropping_the_player_releases_every_plane() {
    let mut video = VideoPlayer::open(Cursor::new(FIXTURE.to_vec())).unwrap();
    video.play().unwrap();
    video.wait_for_next_frame().unwrap();
    video.update(Duration::ZERO).unwrap();
    let held = Arc::clone(&video.current_frame().unwrap().y);
    let plane = Arc::downgrade(&held);
    drop(video);
    drop(held);
    assert!(plane.upgrade().is_none());
}

/// The first fixture packets under new timestamps, on a 1/30 s timebase.
fn ivf(timestamps: &[u64]) -> Vec<u8> {
    ivf_at(30, timestamps)
}

fn ivf_at(rate: u32, timestamps: &[u64]) -> Vec<u8> {
    let mut bytes = FIXTURE[..32].to_vec();
    bytes[16..20].copy_from_slice(&rate.to_le_bytes());
    bytes[20..24].copy_from_slice(&1_u32.to_le_bytes());
    let mut offset = 32;
    for timestamp in timestamps {
        let length = u32::from_le_bytes(FIXTURE[offset..offset + 4].try_into().unwrap()) as usize;
        bytes.extend_from_slice(&FIXTURE[offset..offset + 4]);
        bytes.extend_from_slice(&timestamp.to_le_bytes());
        bytes.extend_from_slice(&FIXTURE[offset + 12..offset + 12 + length]);
        offset += 12 + length;
    }
    bytes
}

fn vp8(bytes: Vec<u8>) -> VideoCore {
    started(Vp8Decoder::open(Cursor::new(bytes)).unwrap())
}

#[test]
fn vp8_starts_at_zero_and_holds_the_last_picture_for_the_final_gap() {
    let mut core = vp8(ivf(&[90, 94]));
    wait(&mut core, 3);
    core.update(Duration::ZERO).unwrap();
    assert_eq!(shown(&core), (0, 0));
    let tick = |index: u64| Duration::from_nanos(index * 1_000_000_000 / 30);
    assert_eq!(core.update(tick(4)).unwrap(), None);
    assert_eq!(shown(&core), (1, 4));
    assert_eq!(core.update(tick(7)).unwrap(), None);
    assert_eq!(core.update(tick(8)).unwrap(), Some(VideoEvent::Ended));
}

#[test]
fn vp8_delivers_the_picture_before_a_truncated_packet() {
    let mut bytes = ivf(&[0, 1]);
    bytes.pop();
    let mut core = vp8(bytes);
    wait(&mut core, 1);
    assert!(matches!(
        core.wait_for_next_frame(),
        Err(VideoError::Ivf(message)) if message.contains("truncated")
    ));
    core.update(at(1_000)).unwrap();
    assert_eq!(shown(&core), (0, 0));
}

#[test]
fn replay_clock_ignores_the_retained_picture() {
    let mut video = VideoPlayer::open(Cursor::new(ivf(&[0, 1, 2, 3]))).unwrap();
    video.play().unwrap();
    for _ in 0..4 {
        video.wait_for_next_frame().unwrap();
    }
    video.update(Duration::ZERO).unwrap();
    video.update(at(70)).unwrap();
    video.stop();
    video.play().unwrap();
    video.wait_for_next_frame().unwrap();
    video.wait_for_next_frame().unwrap();
    video.update(at(5_000)).unwrap();
    assert_eq!(video.current_frame().unwrap().index, 0);
    video.update(at(5_040)).unwrap();
    assert_eq!(video.current_frame().unwrap().index, 1);
    assert_eq!(video.frame_revision(), 4);
}

#[test]
fn rgba8_pixels_pass_through_the_core() {
    let mut fake = Fake::new([7], 8);
    fake.rgba = true;
    let mut core = started(fake);
    wait(&mut core, 1);
    core.update(at(700)).unwrap();
    assert!(matches!(
        &core.current_frame().unwrap().pixels,
        FramePixels::Rgba8(pixels) if **pixels == [7]
    ));
}

#[test]
fn a_next_index_that_does_not_advance_is_a_failure() {
    let mut fake = Fake::new(0..10, 10);
    fake.stuck_at = Some(1);
    let mut core = started(fake);
    wait(&mut core, 1);
    assert!(matches!(
        core.wait_for_next_frame(),
        Err(VideoError::NonIncreasingIndex { asked: 1, next: 1 })
    ));
}

#[test]
fn vp8_rejects_a_picture_that_differs_from_the_header_size() {
    let mut bytes = ivf(&[0]);
    bytes[12..14].copy_from_slice(&95_u16.to_le_bytes());
    let mut core = vp8(bytes);
    assert!(matches!(
        core.wait_for_next_frame(),
        Err(VideoError::Ivf(message)) if message.contains("differs from the header")
    ));
}

/// Two pictures an eighth of a second apart.
fn pair() -> VideoPlayer {
    VideoPlayer::open(Cursor::new(ivf_at(8, &[0, 1]))).unwrap()
}

/// Waits until both pictures and the end of a `pair` run are queued.
fn queue_pair(video: &mut VideoPlayer) {
    for _ in 0..3 {
        video.wait_for_next_frame().unwrap();
    }
}

fn index(video: &VideoPlayer) -> u32 {
    video.current_frame().expect("a picture is shown").index
}

#[test]
fn pause_and_play_before_the_first_update_start_a_replay_at_picture_zero() {
    let mut video = pair();
    assert!(video.current_frame().is_none());
    video.play().unwrap();
    queue_pair(&mut video);
    video.update(at(0)).unwrap();
    video.update(at(125)).unwrap();
    video.stop();
    assert_eq!(index(&video), 1);
    video.play().unwrap();
    video.pause(at(5_000));
    video.play().unwrap();
    queue_pair(&mut video);
    video.update(at(5_000)).unwrap();
    assert_eq!(index(&video), 0);
    video.update(at(5_125)).unwrap();
    assert_eq!(index(&video), 1);
}

#[test]
fn resume_continues_from_the_paused_time() {
    let mut video = pair();
    video.play().unwrap();
    queue_pair(&mut video);
    video.update(at(0)).unwrap();
    video.pause(at(60));
    video.play().unwrap();
    video.update(at(1_000)).unwrap();
    video.update(at(1_064)).unwrap();
    assert_eq!(index(&video), 0);
    video.update(at(1_065)).unwrap();
    assert_eq!(index(&video), 1);
}

#[test]
fn replay_from_the_end_event_repeats_the_pictures_with_new_revisions() {
    let mut video = pair();
    video.play().unwrap();
    let mut seen = Vec::new();
    for start in [0, 1_000] {
        queue_pair(&mut video);
        for offset in [0, 125] {
            assert_eq!(video.update(at(start + offset)).unwrap(), None);
            seen.push((index(&video), video.frame_revision()));
        }
        assert_eq!(video.update(at(start + 249)).unwrap(), None);
        assert_eq!(
            video.update(at(start + 250)).unwrap(),
            Some(VideoEvent::Ended)
        );
        video.stop();
        video.play().unwrap();
    }
    assert_eq!(seen, [(0, 1), (1, 2), (0, 3), (1, 4)]);
}

#[test]
fn an_update_without_a_new_picture_keeps_the_revision_and_planes() {
    let mut video = pair();
    video.play().unwrap();
    queue_pair(&mut video);
    video.update(at(0)).unwrap();
    let before = video.current_frame().unwrap();
    let before = [&before.y, &before.u, &before.v].map(Arc::clone);
    let revision = video.frame_revision();
    video.update(at(100)).unwrap();
    let after = video.current_frame().unwrap();
    assert_eq!(video.frame_revision(), revision);
    for (old, new) in before.iter().zip([&after.y, &after.u, &after.v]) {
        assert!(Arc::ptr_eq(old, new));
    }
}
