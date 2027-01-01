use super::*;
use std::num::NonZeroU32;

struct FailingDecoder;

impl VideoDecoder for FailingDecoder {
    fn info(&self) -> VideoInfo {
        VideoInfo {
            size: [1, 1],
            rate: FrameRate {
                numerator: NonZeroU32::MIN,
                denominator: NonZeroU32::MIN,
            },
            frame_count: None,
        }
    }

    fn frame(&mut self, _index: u64) -> Result<Decoded, DecoderError> {
        Err(VideoError::InvalidHeader.into())
    }

    fn rewind(&mut self) -> Result<(), DecoderError> {
        Ok(())
    }
}

#[test]
fn receive_returns_stored_decode_error_after_worker_disconnects() {
    let mut core = VideoCore::new(Box::new(FailingDecoder));
    core.start().unwrap();
    while core
        .worker
        .as_ref()
        .is_some_and(|worker| !worker.thread.is_finished())
    {
        thread::yield_now();
    }

    assert!(matches!(core.receive(), Err(VideoError::InvalidHeader)));
}
