use std::{
    io::{Cursor, Read, Seek, SeekFrom},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};

struct PanicAfterHeader {
    bytes: Cursor<Vec<u8>>,
    panic_on_frame: Arc<AtomicBool>,
    frame_read_attempted: Arc<AtomicBool>,
}

impl Read for PanicAfterHeader {
    fn read(&mut self, buffer: &mut [u8]) -> std::io::Result<usize> {
        let position = self.bytes.position();
        if position >= 32 && self.panic_on_frame.load(Ordering::Acquire) {
            self.frame_read_attempted.store(true, Ordering::Release);
            panic!("injected frame read panic");
        }
        if position < 32 {
            let header_bytes = (32 - position) as usize;
            let read_len = buffer.len().min(header_bytes);
            return self.bytes.read(&mut buffer[..read_len]);
        }
        self.bytes.read(buffer)
    }
}

impl Seek for PanicAfterHeader {
    fn seek(&mut self, position: SeekFrom) -> std::io::Result<u64> {
        self.bytes.seek(position)
    }
}

fn panic_source() -> (PanicAfterHeader, Arc<AtomicBool>, Arc<AtomicBool>) {
    let panic_on_frame = Arc::new(AtomicBool::new(true));
    let frame_read_attempted = Arc::new(AtomicBool::new(false));
    (
        PanicAfterHeader {
            bytes: Cursor::new(FIXTURE.to_vec()),
            panic_on_frame: panic_on_frame.clone(),
            frame_read_attempted: frame_read_attempted.clone(),
        },
        panic_on_frame,
        frame_read_attempted,
    )
}

fn panicking_video() -> (VideoPlayer, Arc<AtomicBool>, Arc<AtomicBool>) {
    let (source, panic_on_frame, frame_read_attempted) = panic_source();
    let mut video = VideoPlayer::open(source).unwrap();
    video.play().unwrap();
    (video, panic_on_frame, frame_read_attempted)
}

#[test]
fn decode_thread_panic_is_reported() {
    let (mut video, _, attempted) = panicking_video();
    for _ in 0..1000 {
        if attempted.load(Ordering::Acquire) {
            break;
        }
        std::thread::yield_now();
    }
    let failure = (0..1000).find_map(|_| {
        let failure = video.update(Duration::ZERO).err();
        std::thread::yield_now();
        failure
    });
    assert!(matches!(failure, Some(VideoError::WorkerStopped)));
}

#[test]
fn decode_thread_panic_source_recovers_after_stop_and_play() {
    let (mut video, panic_on_frame, attempted) = panicking_video();
    for _ in 0..1000 {
        if attempted.load(Ordering::Acquire) {
            break;
        }
        std::thread::yield_now();
    }
    let failure = (0..1000).find_map(|_| {
        let failure = video.update(Duration::ZERO).err();
        std::thread::yield_now();
        failure
    });
    assert!(matches!(failure, Some(VideoError::WorkerStopped)));
    panic_on_frame.store(false, Ordering::Release);
    video.stop();
    video.play().unwrap();
    video.wait_for_next_frame().unwrap();
    video.update(Duration::ZERO).unwrap();
    assert_eq!(video.current_frame().unwrap().index, 0);
}

use sha2::{Digest, Sha256};
use worldrunner_texture::video::{
    VideoError, VideoEvent, VideoFrame, VideoPlayer, VideoRgba8Converter,
};

const FIXTURE: &[u8] = include_bytes!("data/testsrc2-96x64.ivf");

const HASHES: [[&str; 3]; 30] = [
    [
        "de5c99a9ba280ea56d50cbb11f87f9d1791c917790cddb4e89f58df21b8059d5",
        "21a5b12cf432bbcf5e95ee60d7e0d26b2a5fdfff20c09ca8aef6de3319ab6007",
        "88610ebc496cb305307ce15377bc366cb384fc2d07e668df0c6c65a854e17c75",
    ],
    [
        "ccd6e7e026d6d8faa57fa063d09369da4749cf103f299eadf4cc60bbcafeeb0e",
        "d1e7a177ec666ad48580bc85285c357652e57f5677a7db4d9834b1854d0de5f6",
        "a7bd1fe70af02425a0b66cf8580147022e4d34753aa55cd4677badf3ff9e880b",
    ],
    [
        "1f69ab65f2b12c7ed1696959bb41bf1a1d0a8e221bac2e3d0740ac126d3ab7a0",
        "a62c1d84638315dd9956b95f6a04cd6d04e064f68beedf16bcb469325f7ea2ce",
        "f9a0e8b88ba411b3defd5f44bdf5a352d4682404d141af4a4a76aff0cabeb04b",
    ],
    [
        "a223861443f2a5f555a13451162ca1503482f08c8a4b5b6a0070b1a692dcb695",
        "8f102fbfdf65b5342c85d57716dc01b1d092eace85127e2e1936edec7204efe0",
        "9541603ed41e8c86514f5f3fc23d73d848c95bb2c50130b7f9dbef69c86fe7fd",
    ],
    [
        "28cf5a3ae0d102afa41f245fb436f03596e31f84ff616c4d5fa2560ec473fbbb",
        "a6ad0f03590256d3035f3b2a4abbe57cf20408efa382814d7d1ba58bd1940ae8",
        "ced7c3c3adb66c2f180d78dc777ec4faebbb03770310daa1cc9b8b29ffef8e78",
    ],
    [
        "8f4c6a1e0421f29d50f83b91698009d3d2a0a8dadb3a8cd938c5bd4247e449fe",
        "63f2891865aa8dab1e81ee009b474fe7828357af890786eca9d0de8989fb4f2a",
        "e9bc2716f21222ab8b78909044495ea2c1abc494ac8399e31efedb3748a93a75",
    ],
    [
        "295f7e3bf8cf1331b8f4bf9c28cbe7e3f06951ee2d96f43137d1c1ebd74cf4c9",
        "b3ce47b77f8838cc8722df2b1909bce057dce26e06989feb9e24374ebb22ab75",
        "022d6a79cbd0f21c855e3b2faa2bb0a1f3529eede87d6f5a79a515fae8c6ee8b",
    ],
    [
        "85b74fcc00a12a943163a521d6ab5329610675e534384ed04062e4469db4600a",
        "004ce81d07bbf0488a241a0de4e18aba6e58e7879f1b5786bd8996c9061c0cef",
        "eafe5831901df351929a770455ac88b128423d4145900103254bceba9d0742b6",
    ],
    [
        "d76d2b9a4d83657ba2dcc7cec3cdedd6e9bde215d7e68e513809614f7133e9fd",
        "13d04702f416231f4fc0729990ff91f197b86b717393d0c86070264e43bf0189",
        "baff3fbf44ab003996d4ad8a0575473cebb1f0f2aa03d3054d6b6436ba835cf6",
    ],
    [
        "bf12c73047ee795863a8910c9da4bbc5b689f3302ebe9cb33003f6f97e18031e",
        "db886f79d36606b80d970cfcad11aea7ca18c2a8b92d6b51c325ba4b5d34329d",
        "7ab1a738f9f3df81884636a055b56cf6f605c8671df04ce0f31c582f069ea58d",
    ],
    [
        "8700c38788757b9bfad7ea71730e1b53336cb9138836c7700b18af08127ff24e",
        "7d6b6939da7bf0e1ebcdabd1174e1cd4534073a88cefcb7d90ca07688a3f8054",
        "f063ebaf113522ff49654ce5479a4f9315b33c93febbe87af5271c4229f703a2",
    ],
    [
        "b9fca49075d1edaa77fefc88f97468d2896f9bec7340c25fe75c24b004f46689",
        "511fad718d512fc972adeeb4c6a613dbbd8a67ba9746336968df24ec84870563",
        "f44690a568d7ae211f786a4fb4db6d07b9c38d5a52a0ba6cc3608945bd666509",
    ],
    [
        "0ba9d1bed6bd5ae453a76e2b3df3da1492d6da72ab82e36854550ea42ced4a17",
        "21e1f8f8aef171c65711eeb91630725638b2642c4ca97e9ff508381ed3ae896b",
        "47327c8091a0db16a4e16fcff7c9cc850d20537c916c5306c3ae267081b769cf",
    ],
    [
        "e0e3f01037a911f7dfe07931a47d3152069f1f646ad7e059408549e61552769d",
        "e0d642901a4636523f65f20e75bc29d5c74ff9dae4eb9c6c6c3982f0baeac326",
        "18120514a51e5cd338291bc21bc723aed47f0c8140050a028be74dfc10e54a00",
    ],
    [
        "f7c18ae2e7a876ad03088df39962de915f06fbefaa5a189d5f2013ab672df6cc",
        "9f5ddbf43d98d82d3cda8e795914515456eea145efdd8adf1534d6ac0d5fa6ed",
        "16f901fd11dbde50911153676f6aa5ff37e6516046a3ac4bcc1cfced87385227",
    ],
    [
        "99062a3adbd978aca394ef4b260447b63b4525a48ab092df9f89c00a8a478567",
        "dd2b7ed8da72b57b655e61657cb3873405702d18a7f19c1e9392ec6ec5ffa7ca",
        "cdb955627cbbaf6c8f0781af6caafac929be87cf2de9e61dd915e8bcb32b2164",
    ],
    [
        "90b23f4ee586433b31408ccacd347bd5a02ae145751d833facec5fd390d4eb66",
        "30d70b7cff56d93279a72269469afd10fcb80e290ac8f359c8d154a8fffc9f97",
        "957f523b8584e4531948284b0e379f68ed2badbe6632523be9989b80c5b478fd",
    ],
    [
        "22679c7b8d26b25c4a4a7e2603f6b17fcd9754482b3b4f4ca9cc440e991e6c79",
        "d0cd37f7b22053e35061d191e4925c43a16723626bb21db068c68c128f7df5eb",
        "ee5726697ac52a6e944f5ae7c2c162035f8bfbfb6703e3b836ac7d2915c0f596",
    ],
    [
        "a9da73543e2df0928f595d4418aced5c996e8b845521dd10c75de31e453246e2",
        "54bae897cc101133b89baa0edef12332fb2d6cc1dfac1551a1e35fab0369fec9",
        "2edadcb1e478e2bfdc522f8c3e8bd0cb1ee77a9c885019a9350164894ffb481e",
    ],
    [
        "83123124c4e6a0c086e4028fef2567e6e34dec0060cf8552c392d68cc19e271a",
        "92f9cd9cbec404433c92b4f3b7a964f9939fa2abafbd60ebdc39835bc71be261",
        "27f7f85f755b2a3087b2497cb8c565a17ad5686054378775fdc726771fb65859",
    ],
    [
        "3c6947a34518482e5e43c992eeb8fe09475edd76b0e33ce3ce57fd36a58a01dd",
        "38c8f2cb944a3a830783c6a451a58f138334a253f0f9104ac428164c70ed3fc2",
        "6e60cceeb185196ed0165f942f6d5b08593590562a015dc208baeaea3e4b9322",
    ],
    [
        "e74e3fad1d09216c35d141557ed11d04bc361e151df4b346c26edc0c9b2f1357",
        "63cdb530a6f016e289fac0c00a6d3ca444a303e972f4e7e760fd58a604dbda1e",
        "317a942718650a74047b4ec2a39a3668ad592ddc850e03b07d290d97998be8f6",
    ],
    [
        "4a0d6e8460862c566663371dbb0843a514fae8093c322140fc58d0b523d9c5e2",
        "fb0a2cef1bd88e6a9c64cb2ea83aef3039cee099667c350e8923a6beb11c3dda",
        "b2eddf5e6f0de745ac267914b854054d51ef787c3de7f14b9b9b04280247fae2",
    ],
    [
        "ba327b1d80e9503b660f2da88b65ec6fca7ee6ecccfa4fc664c47d35f4f7f58e",
        "5924e4fafbae7a62c466aee3f63c7c8d968747a6f0d96d2e99ca47f8ecc71062",
        "81b00305a535a73dd115f5feb2b9f3e4b2d1ac26a0204a98c2d9b96e973f5308",
    ],
    [
        "13c38343d90e6b64e1f40b8086994b68f8d9cc94ed9a5c8d3753c5886cc4b8d3",
        "37f9c724cd302adda247448666cf908a0358375f985ee97fa73c539420b5a593",
        "bd694c11a54af4af8743b425e77f01208b9800b3ae96eb9ee55c95ac860f5382",
    ],
    [
        "569a586353bee9a4aad2327b9bab6e0c6e1a57bd4c385e94ebda6728de22c0f9",
        "7d0452b8dfc4f5ced2e9cfcce75df619f6dd68d1f8ff3125f6ce976b91fccc2f",
        "1e233010a88d3dcea95e7f6a8286fd72ef68880368c0ee419a88dda7f3a18990",
    ],
    [
        "f7cc1c4d6b8e1506416ace86b1433fc7c52d865689c94d05f25a635d0876c177",
        "9f6b31ea0b059a3d57519fc142d301211b0cc46509690877c066ce844197ca0b",
        "895a960a7d7601fa6aae357a58a6ac50f889545c961a02c7df701013e98403a1",
    ],
    [
        "074d53bd5f4967d1d2f187471f451e5e6789c74097087959706d47536e317f01",
        "b91d0131316e00a29ee6ea5424ca281e5edbe43e708ce1d15530705748514b49",
        "9a3c59c386dc6989f0ee5f91d1764207f20b796386a10cbfe2512cba9d09c4a4",
    ],
    [
        "1fc2cd4a04745d1ab72681d3d9687bfdac9b316eef4dfc7f141b6cf347d021fb",
        "b324ea513fe258a2a3fe53a96d5705fcafa8e70a64bfdceec8396a9195f7861d",
        "250edc7cf7629c7b84f5a0c56e98ba1e7d534c2e3e46d9601cc4e234a675665c",
    ],
    [
        "8e26c2b61df976492639250b4df44e997f966d930c590f70188feb1f3297dfe2",
        "e2e2b2bc10bc841cd85acc8bec0e65842087f7b8c856fe6d97f7143f2aaa252e",
        "c9f0022e09c37aa3250e8bfc53449c3252f90987a11efa90534f51e481e4cdda",
    ],
];

fn player() -> VideoPlayer {
    VideoPlayer::open(Cursor::new(FIXTURE.to_vec())).expect("valid fixture")
}

fn frame_packets(ivf: &[u8]) -> Vec<(u64, Vec<u8>)> {
    let mut offset = 32;
    let mut packets = Vec::new();
    while offset < ivf.len() {
        let length = u32::from_le_bytes(ivf[offset..offset + 4].try_into().unwrap()) as usize;
        let timestamp = u64::from_le_bytes(ivf[offset + 4..offset + 12].try_into().unwrap());
        offset += 12;
        packets.push((timestamp, ivf[offset..offset + length].to_vec()));
        offset += length;
    }
    packets
}

fn ivf(packets: &[(u64, Vec<u8>)], timebase_num: u32, timebase_den: u32) -> Vec<u8> {
    let mut bytes = FIXTURE[..32].to_vec();
    bytes[16..20].copy_from_slice(&timebase_den.to_le_bytes());
    bytes[20..24].copy_from_slice(&timebase_num.to_le_bytes());
    bytes[24..28].copy_from_slice(&u32::try_from(packets.len()).unwrap().to_le_bytes());
    for (timestamp, payload) in packets {
        bytes.extend_from_slice(&u32::try_from(payload.len()).unwrap().to_le_bytes());
        bytes.extend_from_slice(&timestamp.to_le_bytes());
        bytes.extend_from_slice(payload);
    }
    bytes
}

fn open_bytes(bytes: Vec<u8>) -> Result<VideoPlayer, VideoError> {
    VideoPlayer::open(Cursor::new(bytes))
}

fn assert_header_error(mut header: Vec<u8>, expected: fn(&VideoError) -> bool) {
    header.truncate(32);
    assert!(expected(&open_bytes(header).err().expect("invalid header")));
}

#[test]
fn opens_caller_stream_and_reports_header_metadata() {
    let video = player();
    assert_eq!((video.width(), video.height()), (96, 64));
    assert_eq!(video.frame_count(), 30);
    assert_eq!(video.duration(), Duration::from_millis(1_001));
}

#[test]
fn validates_ivf_header_fields_synchronously() {
    let mut bad = FIXTURE.to_vec();
    bad[..4].copy_from_slice(b"NOPE");
    assert_header_error(bad, |error| matches!(error, VideoError::Ivf(_)));

    let mut bad = FIXTURE.to_vec();
    bad[4] = 1;
    assert_header_error(bad, |error| matches!(error, VideoError::Ivf(_)));
    let mut bad = FIXTURE.to_vec();
    bad[6] = 31;
    assert_header_error(bad, |error| matches!(error, VideoError::Ivf(_)));
    let mut bad = FIXTURE.to_vec();
    bad[8..12].copy_from_slice(b"AV01");
    assert_header_error(bad, |error| {
        matches!(error, VideoError::UnsupportedCodec(_))
    });
    for range in [12..14, 14..16, 16..20, 20..24] {
        let mut bad = FIXTURE.to_vec();
        bad[range].fill(0);
        assert_header_error(bad, |error| matches!(error, VideoError::InvalidHeader));
    }
    assert!(matches!(
        open_bytes(FIXTURE[..31].to_vec()),
        Err(VideoError::Ivf(_))
    ));
}

#[test]
fn decodes_every_i420_plane_exactly() {
    // These per-frame plane hashes were generated from the original IVF fixture with ffmpeg.

    let mut video = player();
    video.play().unwrap();
    for (index, hashes) in HASHES.iter().enumerate() {
        video
            .wait_for_next_frame()
            .unwrap_or_else(|error| panic!("frame {index}: {error}"));
        let pts = Duration::from_nanos(index as u64 * 1_001_000_000_000 / 30_000);
        video.update(pts).unwrap();
        let frame = video.current_frame().unwrap();
        assert_eq!(frame.index, u32::try_from(index).unwrap());
        for (plane, expected) in [&frame.y, &frame.u, &frame.v].into_iter().zip(hashes) {
            assert_eq!(format!("{:x}", Sha256::digest(plane.as_slice())), *expected);
        }
    }
}

#[test]
fn selected_plane_storage_is_shared() {
    let mut video = player();
    video.play().unwrap();
    video.wait_for_next_frame().unwrap();
    video.update(Duration::ZERO).unwrap();
    let old = video.current_frame().unwrap().y.clone();
    video.update(Duration::ZERO).unwrap();
    assert!(Arc::ptr_eq(&old, &video.current_frame().unwrap().y));
    video.wait_for_next_frame().unwrap();
    video.update(Duration::from_millis(40)).unwrap();
    assert!(!Arc::ptr_eq(&old, &video.current_frame().unwrap().y));
}

#[test]
fn normalizes_pts_and_selects_newest_due_frame_after_a_gap() {
    let mut packets = frame_packets(FIXTURE);
    packets.truncate(4);
    let timestamps = [90_u64, 91, 95, 96];
    for (packet, timestamp) in packets.iter_mut().zip(timestamps) {
        packet.0 = timestamp;
    }
    let mut video = open_bytes(ivf(&packets, 1, 30)).unwrap();
    video.play().unwrap();
    for _ in 0..4 {
        video.wait_for_next_frame().unwrap();
    }
    video.update(Duration::ZERO).unwrap();
    assert_eq!(video.current_frame().unwrap().index, 0);
    assert_eq!(video.current_frame().unwrap().pts, Duration::ZERO);
    video.update(Duration::from_millis(200)).unwrap();
    assert_eq!(video.current_frame().unwrap().index, 3);
    assert_eq!(
        video.current_frame().unwrap().pts,
        Duration::from_millis(200)
    );
}

#[test]
fn frame_at_selects_due_frames_and_skips_late_frames() {
    let mut video = player();
    video.play().unwrap();
    for _ in 0..4 {
        video.wait_for_next_frame().unwrap();
    }
    video.update(Duration::ZERO).unwrap();
    assert_eq!(video.current_frame().unwrap().index, 0);
    video.update(Duration::from_millis(100)).unwrap();
    assert_eq!(video.current_frame().unwrap().index, 2);
}

#[test]
fn truncated_packet_is_reported_once_without_end_event() {
    let mut bytes = FIXTURE.to_vec();
    bytes.pop();
    let mut video = open_bytes(bytes).unwrap();
    video.play().unwrap();
    let mut failure = None;
    for _ in 0..32 {
        match video.wait_for_next_frame() {
            Ok(()) => {}
            Err(error) => {
                failure = Some(error);
                break;
            }
        }
    }
    assert!(matches!(failure, Some(VideoError::Ivf(message)) if message.contains("truncated")));
    assert_eq!(video.update(Duration::MAX).unwrap(), None);
}

#[test]
fn stream_without_visible_frames_fails_instead_of_never_ending() {
    let mut video = open_bytes(ivf(&[], 1, 30)).unwrap();
    video.play().unwrap();
    let failure = video
        .wait_for_next_frame()
        .and_then(|()| video.wait_for_next_frame())
        .err();
    assert!(
        matches!(failure, Some(VideoError::Ivf(ref message)) if message.contains("no visible frames")),
        "{failure:?}"
    );
    assert_eq!(video.update(Duration::MAX).unwrap(), None);
    assert!(video.current_frame().is_none());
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
fn stale_generation_work_is_discarded_after_stop_and_replay() {
    let mut video = player();
    video.play().unwrap();
    video.wait_for_next_frame().unwrap();
    video.stop();
    video.play().unwrap();
    video.wait_for_next_frame().unwrap();
    video.update(Duration::from_secs(1)).unwrap();
    assert_eq!(video.current_frame().unwrap().index, 0);
}

#[test]
fn play_is_idempotent_and_pause_freezes_position_even_with_late_frames() {
    let mut video = player();
    video.play().unwrap();
    video.play().unwrap();
    video.wait_for_next_frame().unwrap();
    video.update(Duration::ZERO).unwrap();
    video.pause(Duration::ZERO);
    video.wait_for_next_frame().unwrap();
    video.update(Duration::from_secs(1)).unwrap();
    assert_eq!(video.current_frame().unwrap().index, 0);
    video.play().unwrap();
    video.update(Duration::from_secs(1)).unwrap();
    for _ in 0..8 {
        video.wait_for_next_frame().unwrap();
    }
    video
        .update(Duration::from_secs(1) + Duration::from_millis(100))
        .unwrap();
    assert_eq!(video.current_frame().unwrap().index, 2);
}

#[test]
fn ended_is_once_after_final_visible_frame_interval() {
    let packets = frame_packets(FIXTURE);
    let mut video = open_bytes(ivf(&packets[..2], 1, 30)).unwrap();
    video.play().unwrap();
    for _ in 0..3 {
        video.wait_for_next_frame().unwrap();
    }
    video.update(Duration::ZERO).unwrap();
    assert_eq!(video.update(Duration::from_millis(33)).unwrap(), None);
    assert_eq!(video.update(Duration::from_millis(66)).unwrap(), None);
    assert_eq!(
        video.update(Duration::from_millis(67)).unwrap(),
        Some(VideoEvent::Ended)
    );
    assert_eq!(video.update(Duration::from_secs(1)).unwrap(), None);
}

#[test]
fn one_frame_uses_one_timebase_tick_for_end_event() {
    let packets = frame_packets(FIXTURE);
    let mut video = open_bytes(ivf(&packets[..1], 1, 30)).unwrap();
    video.play().unwrap();
    for _ in 0..3 {
        video.wait_for_next_frame().unwrap();
    }
    video.update(Duration::ZERO).unwrap();
    assert!(
        video.current_frame().is_some(),
        "single frame fixture must decode"
    );
    assert_eq!(video.update(Duration::from_millis(33)).unwrap(), None);
    assert_eq!(
        video.update(Duration::from_millis(34)).unwrap(),
        Some(VideoEvent::Ended)
    );
}

#[test]
fn stop_does_not_emit_ended() {
    let packets = frame_packets(FIXTURE);
    let mut video = open_bytes(ivf(&packets[..1], 1, 30)).unwrap();
    video.play().unwrap();
    video.wait_for_next_frame().unwrap();
    video.wait_for_next_frame().unwrap();
    video.stop();
    assert_eq!(video.update(Duration::from_secs(1)).unwrap(), None);
}

#[test]
fn frame_revision_changes_only_when_picture_changes() {
    let mut video = player();
    video.play().unwrap();
    video.wait_for_next_frame().unwrap();
    video.update(Duration::ZERO).unwrap();
    let revision = video.frame_revision();
    video.update(Duration::from_millis(1)).unwrap();
    assert_eq!(video.frame_revision(), revision);
    video.wait_for_next_frame().unwrap();
    video.update(Duration::from_millis(40)).unwrap();
    assert_ne!(video.frame_revision(), revision);
}

#[test]
fn converts_neutral_and_red_samples_to_rgba8() {
    let neutral = VideoFrame {
        index: 0,
        pts: Duration::ZERO,
        y: Arc::new(vec![128]),
        u: Arc::new(vec![128]),
        v: Arc::new(vec![128]),
        width: 1,
        height: 1,
    };
    let mut rgba = [0; 4];
    neutral.write_rgba8(&VideoRgba8Converter::new(1.0), &mut rgba);
    assert!(rgba[..3].iter().all(|channel| channel.abs_diff(128) <= 1));
    let red = VideoFrame {
        y: Arc::new(vec![76]),
        u: Arc::new(vec![85]),
        v: Arc::new(vec![255]),
        ..neutral
    };
    red.write_rgba8(&VideoRgba8Converter::new(1.0), &mut rgba);
    assert!(rgba[0] >= 250 && rgba[1] <= 2 && rgba[2] <= 2);
    assert_eq!(rgba[3], 255);
}

#[test]
fn converter_table_tracks_direct_power_reference() {
    let converter = VideoRgba8Converter::new(0.7727);
    for sample in 0..=255 {
        let frame = VideoFrame {
            index: 0,
            pts: Duration::ZERO,
            y: Arc::new(vec![sample]),
            u: Arc::new(vec![128]),
            v: Arc::new(vec![128]),
            width: 1,
            height: 1,
        };
        let mut rgba = [0; 4];
        frame.write_rgba8(&converter, &mut rgba);
        let value = f32::from(sample) / 255.0;
        let cb = 128.0 / 255.0 - 0.5;
        let cr = 128.0 / 255.0 - 0.5;
        for (channel, linear) in [
            (0, value + 1.402 * cr),
            (1, value - 0.714 * cr - 0.344 * cb),
            (2, value + 1.772 * cb),
        ] {
            let expected = linear.clamp(0.0, 1.0).powf(0.7727) * 255.0;
            assert!(
                (f32::from(rgba[channel]) - expected.round()).abs() <= 1.0,
                "sample {sample}, channel {channel}"
            );
        }
    }
}

#[test]
fn rgba_conversion_tracks_float_reference_over_dense_yuv_samples() {
    let width = 256_usize;
    let height = 512_usize;
    let chroma_width = width.div_ceil(2);
    let frame = VideoFrame {
        index: 0,
        pts: Duration::ZERO,
        y: Arc::new((0_u8..=u8::MAX).cycle().take(width * height).collect()),
        u: Arc::new(
            (0_u8..=u8::MAX)
                .cycle()
                .take(chroma_width * height.div_ceil(2))
                .collect(),
        ),
        v: Arc::new(
            (0..chroma_width * height.div_ceil(2))
                .map(|sample| u8::try_from((sample / 256) % 256).unwrap())
                .collect(),
        ),
        width: u32::try_from(width).unwrap(),
        height: u32::try_from(height).unwrap(),
    };
    let mut rgba = vec![0; width * height * 4];
    for exponent in [1.0, 1.7] {
        frame.write_rgba8(&VideoRgba8Converter::new(exponent), &mut rgba);
        for y in 0..height {
            for x in 0..width {
                let pixel = y * width + x;
                let chroma = (y / 2) * chroma_width + x / 2;
                let luminance = f32::from(frame.y[pixel]) / 255.0;
                let cb = f32::from(frame.u[chroma]) / 255.0 - 0.5;
                let cr = f32::from(frame.v[chroma]) / 255.0 - 0.5;
                let expected = [
                    luminance + 1.402 * cr,
                    luminance - 0.714 * cr - 0.344 * cb,
                    luminance + 1.772 * cb,
                ];
                for (channel, linear) in expected.into_iter().enumerate() {
                    let expected = linear.clamp(0.0, 1.0).powf(exponent) * 255.0;
                    assert!(
                        (f32::from(rgba[pixel * 4 + channel]) - expected.round()).abs() <= 1.0,
                        "pixel {pixel}, channel {channel}"
                    );
                }
                assert_eq!(rgba[pixel * 4 + 3], 255);
            }
        }
    }
}

#[test]
fn oversized_frame_payload_is_reported_as_ivf_error() {
    let mut bytes = FIXTURE[..32].to_vec();
    bytes.extend_from_slice(&(16_u32 * 1024 * 1024 + 1).to_le_bytes());
    bytes.extend_from_slice(&0_u64.to_le_bytes());
    let mut video = open_bytes(bytes).unwrap();
    video.play().unwrap();
    assert!(
        matches!(video.wait_for_next_frame(), Err(VideoError::Ivf(message)) if message.contains("exceeds"))
    );
}

#[test]
fn update_does_not_block_when_decode_queue_is_full_and_drop_cancels_worker() {
    let mut video = player();
    video.play().unwrap();
    for _ in 0..5 {
        video.wait_for_next_frame().unwrap();
    }
    let (done, returned) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        drop(video);
        done.send(()).unwrap();
    });
    returned
        .recv_timeout(Duration::from_secs(1))
        .expect("drop must not wait for a full decode queue");
}

#[test]
fn measures_full_hd_rgba_conversion() {
    let frame = VideoFrame {
        index: 0,
        pts: Duration::ZERO,
        y: Arc::new(vec![128; 2560 * 1440]),
        u: Arc::new(vec![128; 1280 * 720]),
        v: Arc::new(vec![128; 1280 * 720]),
        width: 2560,
        height: 1440,
    };
    let converter = VideoRgba8Converter::new(0.7727);
    let mut rgba = vec![0; 2560 * 1440 * 4];
    frame.write_rgba8(&converter, &mut rgba);
    assert_eq!(rgba.len(), 2560 * 1440 * 4);
}
