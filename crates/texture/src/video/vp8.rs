use std::{
    io::{BufReader, Read, Seek, SeekFrom},
    num::NonZeroU32,
    sync::Arc,
};

use super::{Decoded, DecoderError, FramePixels, FrameRate, VideoDecoder, VideoError, VideoInfo};

const IVF_HEADER_SIZE: usize = 32;
const IVF_FRAME_HEADER_SIZE: usize = 12;
const MAX_FRAME_PAYLOAD_SIZE: usize = 16 * 1024 * 1024;

/// What follows the picture last handed out. It is read one step early so that the
/// decoder can say when the next picture is due.
enum Ahead {
    Picture { tick: u64, pixels: FramePixels },
    End(u64),
    Failed(VideoError),
}

/// VP8 in IVF. An index is a tick of the IVF timebase, counted from the first visible
/// picture. The last picture is held for the gap between the final two, or for one tick
/// in a one-picture stream.
pub struct Vp8Decoder<R> {
    reader: BufReader<R>,
    info: VideoInfo,
    vp8: vp8_decoder::Decoder,
    payload: Vec<u8>,
    first_timestamp: Option<u64>,
    last_tick: Option<u64>,
    last_gap: u64,
    ahead: Option<Ahead>,
}

impl<R: Read + Seek + Send> Vp8Decoder<R> {
    /// Reads and validates the IVF header.
    pub fn open(source: R) -> Result<Self, VideoError> {
        let mut reader = BufReader::new(source);
        let info = read_header(&mut reader)?;
        Ok(Self {
            reader,
            info,
            vp8: vp8_decoder::Decoder::new(),
            payload: Vec::new(),
            first_timestamp: None,
            last_tick: None,
            last_gap: 1,
            ahead: None,
        })
    }

    /// Reads one packet into `payload` and returns its timestamp.
    fn read_packet(&mut self) -> Result<Option<u64>, VideoError> {
        let mut header = [0; IVF_FRAME_HEADER_SIZE];
        if self.reader.read(&mut header[..1])? == 0 {
            return Ok(None);
        }
        self.reader
            .read_exact(&mut header[1..])
            .map_err(ivf_read_error("truncated frame header"))?;
        let [s0, s1, s2, s3, timestamp @ ..] = header;
        let size = usize::try_from(u32::from_le_bytes([s0, s1, s2, s3]))
            .ok()
            .filter(|&size| size <= MAX_FRAME_PAYLOAD_SIZE)
            .ok_or_else(|| {
                VideoError::Ivf(format!(
                    "frame payload exceeds {MAX_FRAME_PAYLOAD_SIZE} bytes"
                ))
            })?;
        self.payload.resize(size, 0);
        self.reader
            .read_exact(&mut self.payload)
            .map_err(ivf_read_error("truncated frame payload"))?;
        Ok(Some(u64::from_le_bytes(timestamp)))
    }

    fn read_picture(&mut self) -> Result<Option<(u64, FramePixels)>, VideoError> {
        while let Some(timestamp) = self.read_packet()? {
            if let Some(picture) = self.vp8.decode(&self.payload)? {
                let size = [picture.width, picture.height];
                if size != self.info.size {
                    return Err(VideoError::Ivf(format!(
                        "picture size {size:?} differs from the header"
                    )));
                }
                return Ok(Some((timestamp, yuv420(picture.to_i420(), size)?)));
            }
        }
        Ok(None)
    }

    fn read_ahead(&mut self) -> Ahead {
        match self.read_picture() {
            Ok(Some((timestamp, pixels))) => self.place(timestamp, pixels),
            Ok(None) => match self.last_tick {
                Some(last) => Ahead::End(last.saturating_add(self.last_gap)),
                // Without a picture there is no final dwell to end on.
                None => Ahead::Failed(VideoError::Ivf("stream has no visible frames".to_owned())),
            },
            Err(error) => Ahead::Failed(error),
        }
    }

    fn place(&mut self, timestamp: u64, pixels: FramePixels) -> Ahead {
        let first = *self.first_timestamp.get_or_insert(timestamp);
        let mut tick = timestamp.saturating_sub(first);
        if let Some(last) = self.last_tick {
            // Each picture needs its own index, even with a repeated or backward timestamp.
            tick = tick.max(last.saturating_add(1));
            self.last_gap = tick - last;
        }
        self.last_tick = Some(tick);
        Ahead::Picture { tick, pixels }
    }
}

impl<R: Read + Seek + Send> VideoDecoder for Vp8Decoder<R> {
    fn info(&self) -> VideoInfo {
        self.info
    }

    fn frame(&mut self, index: u64) -> Result<Decoded, DecoderError> {
        let mut ahead = match self.ahead.take() {
            Some(ahead) => ahead,
            None => self.read_ahead(),
        };
        let mut shown = None;
        while let Ahead::Picture { tick, pixels } = ahead {
            if tick > index {
                ahead = Ahead::Picture { tick, pixels };
                break;
            }
            shown = Some(pixels);
            ahead = self.read_ahead();
        }
        let due = match &ahead {
            Ahead::Picture { tick, .. } | Ahead::End(tick) => Some(*tick),
            Ahead::Failed(_) => None,
        };
        let next = due.map(|tick| tick.max(index.saturating_add(1)));
        let decoded = match (shown, ahead) {
            // A failure waits until the picture before it has been handed out.
            (Some(pixels), ahead) => {
                self.ahead = Some(ahead);
                Decoded::Frame { pixels, next }
            }
            (None, Ahead::Failed(error)) => return Err(error.into()),
            (None, Ahead::End(end)) if index >= end => {
                self.ahead = Some(Ahead::End(end));
                Decoded::End
            }
            (None, ahead) => {
                self.ahead = Some(ahead);
                Decoded::Unchanged { next }
            }
        };
        Ok(decoded)
    }

    fn rewind(&mut self) -> Result<(), DecoderError> {
        self.reader
            .seek(SeekFrom::Start(IVF_HEADER_SIZE as u64))
            .map_err(VideoError::from)?;
        self.vp8 = vp8_decoder::Decoder::new();
        self.first_timestamp = None;
        self.last_tick = None;
        self.last_gap = 1;
        self.ahead = None;
        Ok(())
    }
}

fn read_header(reader: &mut impl Read) -> Result<VideoInfo, VideoError> {
    let mut header = [0; IVF_HEADER_SIZE];
    reader
        .read_exact(&mut header)
        .map_err(ivf_read_error("truncated IVF header"))?;
    if &header[..4] != b"DKIF" {
        return Err(VideoError::Ivf("no DKIF signature".into()));
    }
    let short = |at: usize| u16::from_le_bytes([header[at], header[at + 1]]);
    let long = |at: usize| {
        u32::from_le_bytes([header[at], header[at + 1], header[at + 2], header[at + 3]])
    };
    if short(4) != 0 || short(6) != 32 {
        return Err(VideoError::Ivf("unsupported IVF header".into()));
    }
    let fourcc = [header[8], header[9], header[10], header[11]];
    if fourcc != *b"VP80" {
        return Err(VideoError::UnsupportedCodec(fourcc));
    }
    let size = [u32::from(short(12)), u32::from(short(14))];
    // The IVF timebase is seconds per tick, so the rate is its inverse.
    let numerator = NonZeroU32::new(long(16)).ok_or(VideoError::InvalidHeader)?;
    let denominator = NonZeroU32::new(long(20)).ok_or(VideoError::InvalidHeader)?;
    if size.contains(&0) {
        return Err(VideoError::InvalidHeader);
    }
    Ok(VideoInfo {
        size,
        rate: FrameRate {
            numerator,
            denominator,
        },
        frame_count: Some(u64::from(long(24))),
    })
}

fn yuv420(mut planes: Vec<u8>, [width, height]: [u32; 2]) -> Result<FramePixels, VideoError> {
    let area = |width: u32, height: u32| -> Option<usize> {
        usize::try_from(width)
            .ok()?
            .checked_mul(usize::try_from(height).ok()?)
    };
    let luma = area(width, height).ok_or(VideoError::InvalidHeader)?;
    let chroma = area(width.div_ceil(2), height.div_ceil(2)).ok_or(VideoError::InvalidHeader)?;
    let chroma_end = luma.checked_add(chroma).ok_or(VideoError::InvalidHeader)?;
    let expected = chroma_end
        .checked_add(chroma)
        .ok_or(VideoError::InvalidHeader)?;
    if planes.len() < expected {
        return Err(VideoError::InvalidHeader);
    }
    let v = planes.split_off(chroma_end);
    let u = planes.split_off(luma);
    Ok(FramePixels::Yuv420([
        Arc::new(planes),
        Arc::new(u),
        Arc::new(v),
    ]))
}

fn ivf_read_error(message: &'static str) -> impl FnOnce(std::io::Error) -> VideoError {
    move |error| {
        if error.kind() == std::io::ErrorKind::UnexpectedEof {
            VideoError::Ivf(message.into())
        } else {
            VideoError::Io(error)
        }
    }
}
