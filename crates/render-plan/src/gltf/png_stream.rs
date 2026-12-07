use std::io::{self, BufRead, Read, Seek, SeekFrom};

use png::ColorType;

use super::{GltfError, image_headers::PngHeader, images::ImageInput, png_inflate::Scanlines};

const SIGNATURE: &[u8] = b"\x89PNG\r\n\x1a\n";

struct Chunk<'a> {
    kind: [u8; 4],
    encoded: &'a [u8],
    tail: &'a [u8],
}

impl<'a> Chunk<'a> {
    fn split(bytes: &'a [u8]) -> Option<Self> {
        let (&[a, b, c, d, k0, k1, k2, k3], _) = bytes.split_first_chunk()?;
        let length = u32::from_be_bytes([a, b, c, d]);
        if length > i32::MAX as u32 {
            return None;
        }
        let (encoded, tail) = bytes.split_at_checked((length as usize).checked_add(12)?)?;
        Some(Self {
            kind: [k0, k1, k2, k3],
            encoded,
            tail,
        })
    }

    fn payload_len(&self) -> usize {
        self.encoded.len() - 12
    }

    fn payload(&self) -> &[u8] {
        &self.encoded[8..self.encoded.len() - 4]
    }

    fn valid_crc(&self) -> bool {
        let Some((body, checksum)) = self.encoded.split_last_chunk::<4>() else {
            return false;
        };
        crc32fast::hash(&body[4..]) == u32::from_be_bytes(*checksum)
    }

    fn retained(&self) -> bool {
        matches!(&self.kind, b"IHDR" | b"PLTE" | b"tRNS" | b"IDAT" | b"IEND")
    }
}

/// Streams the rewritten PNG without allocating a second copy of its encoded pixels.
pub(super) struct PixelPng<'a> {
    source: &'a [u8],
    position: usize,
    length: usize,
    current: &'a [u8],
    remaining: &'a [u8],
}

impl<'a> PixelPng<'a> {
    pub(super) fn new(
        input: &ImageInput<'a>,
        header: &PngHeader,
        scratch_limit: usize,
    ) -> Result<Self, GltfError> {
        let bytes = input
            .bytes
            .strip_prefix(SIGNATURE)
            .ok_or_else(|| input.error("missing PNG signature"))?;
        let length = validate_chunks(bytes, input, header, scratch_limit)?;
        Ok(Self {
            source: bytes,
            position: 0,
            length,
            current: SIGNATURE,
            remaining: bytes,
        })
    }
}

#[derive(Clone, Copy)]
enum Phase {
    Header,
    BeforeData { palette: Option<usize>, trns: bool },
    Data,
    AfterData,
}

fn validate_chunks(
    mut bytes: &[u8],
    input: &ImageInput<'_>,
    header: &PngHeader,
    scratch_limit: usize,
) -> Result<usize, GltfError> {
    let mut length = SIGNATURE.len();
    let mut phase = Phase::Header;
    let mut scanlines = Scanlines::new(header, input, scratch_limit)?;
    loop {
        let chunk =
            Chunk::split(bytes).ok_or_else(|| input.error("truncated or oversized PNG chunk"))?;
        if chunk.retained() {
            if !chunk.valid_crc() {
                return Err(input.error("invalid PNG pixel chunk CRC"));
            }
            length += chunk.encoded.len();
        }
        if &chunk.kind == b"IEND" {
            let aligned_tail = chunk.tail.len() <= 3 && chunk.tail.iter().all(|&byte| byte == 0);
            if matches!(phase, Phase::Data | Phase::AfterData)
                && chunk.payload_len() == 0
                && aligned_tail
            {
                scanlines.finish().map_err(|reason| input.error(reason))?;
                return Ok(length);
            }
            return Err(input.error("invalid PNG end chunk or missing IDAT"));
        }
        if matches!(&chunk.kind, b"acTL" | b"fcTL" | b"fdAT") {
            return Err(input.unsupported("animated PNG"));
        }
        phase = advance(phase, &chunk, header).map_err(|reason| input.error(reason))?;
        if &chunk.kind == b"IDAT" {
            scanlines
                .idat(chunk.payload())
                .map_err(|reason| input.error(reason))?;
        }
        bytes = chunk.tail;
    }
}

fn advance(phase: Phase, chunk: &Chunk<'_>, header: &PngHeader) -> Result<Phase, &'static str> {
    use Phase::{AfterData, BeforeData, Data, Header};
    let len = chunk.payload_len();
    match (phase, &chunk.kind) {
        (Header, b"IHDR") if len == 13 => Ok(BeforeData {
            palette: None,
            trns: false,
        }),
        (Header, _) | (_, b"IHDR") => Err("PNG must start with exactly one IHDR"),
        (
            BeforeData {
                palette: None,
                trns: false,
            },
            b"PLTE",
        ) => Ok(BeforeData {
            palette: Some(palette_size(header, len)?),
            trns: false,
        }),
        (_, b"PLTE") => Err("PNG PLTE must occur once before tRNS and IDAT"),
        (
            BeforeData {
                palette,
                trns: false,
            },
            b"tRNS",
        ) if valid_trns(header, palette, chunk.payload()) => Ok(BeforeData {
            palette,
            trns: true,
        }),
        (_, b"tRNS") => Err("invalid PNG tRNS samples, length, colour type or order"),
        (BeforeData { palette: None, .. }, b"IDAT") if header.color == ColorType::Indexed => {
            Err("indexed PNG requires PLTE before IDAT")
        }
        (AfterData, b"IDAT") => Err("nonconsecutive PNG IDAT chunks"),
        (_, b"IDAT") => Ok(Data),
        (_, kind) if !kind[0].is_ascii_lowercase() => Err("unrecognized critical PNG chunk"),
        (Data, _) => Ok(AfterData),
        _ => Ok(phase),
    }
}

fn palette_size(header: &PngHeader, bytes: usize) -> Result<usize, &'static str> {
    let entries = bytes / 3;
    let max_entries = 1 << (header.depth as u8).min(8);
    if matches!(
        header.color,
        ColorType::Grayscale | ColorType::GrayscaleAlpha
    ) || !bytes.is_multiple_of(3)
        || !(1..=max_entries).contains(&entries)
    {
        return Err("invalid PNG PLTE length or colour type");
    }
    Ok(entries)
}

fn valid_trns(header: &PngHeader, palette: Option<usize>, payload: &[u8]) -> bool {
    let valid_samples = || {
        payload
            .as_chunks::<2>()
            .0
            .iter()
            .all(|&sample| u32::from(u16::from_be_bytes(sample)) < (1 << header.depth as u8))
    };
    match header.color {
        ColorType::Grayscale => payload.len() == 2 && valid_samples(),
        ColorType::Rgb => payload.len() == 6 && valid_samples(),
        ColorType::Indexed => palette.is_some_and(|entries| (1..=entries).contains(&payload.len())),
        ColorType::GrayscaleAlpha | ColorType::Rgba => false,
    }
}

impl Read for PixelPng<'_> {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        let read = self.fill_buf()?.read(buffer)?;
        self.consume(read);
        Ok(read)
    }
}

impl BufRead for PixelPng<'_> {
    fn fill_buf(&mut self) -> io::Result<&[u8]> {
        if self.position == self.length {
            return Ok(&[]);
        }
        while self.current.is_empty() && !self.remaining.is_empty() {
            let chunk = Chunk::split(self.remaining).ok_or(io::ErrorKind::InvalidData)?;
            self.remaining = chunk.tail;
            if chunk.retained() {
                self.current = chunk.encoded;
            }
        }
        Ok(self.current)
    }

    fn consume(&mut self, amount: usize) {
        let consumed = amount.min(self.current.len());
        self.position += consumed;
        self.current = self
            .current
            .get(consumed..)
            .expect("consumed a bounded count");
    }
}

impl Seek for PixelPng<'_> {
    fn seek(&mut self, from: SeekFrom) -> io::Result<u64> {
        let target = match from {
            SeekFrom::Start(n) => usize::try_from(n).ok(),
            SeekFrom::Current(n) => offset(self.position, n),
            SeekFrom::End(n) => offset(self.length, n),
        }
        .filter(|&target| target <= self.length)
        .ok_or(io::ErrorKind::InvalidInput)?;
        if target < self.position {
            self.position = 0;
            self.current = SIGNATURE;
            self.remaining = self.source;
        }
        while self.position < target {
            let available = self.fill_buf()?.len();
            if available == 0 {
                return Err(io::ErrorKind::UnexpectedEof.into());
            }
            self.consume(available.min(target - self.position));
        }
        Ok(self.position as u64)
    }
}

fn offset(base: usize, delta: i64) -> Option<usize> {
    usize::try_from((base as u64).checked_add_signed(delta)?).ok()
}
