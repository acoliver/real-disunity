use std::io::{self, BufRead, Read, Seek, SeekFrom};

use super::{GltfError, images::ImageInput};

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
    pub(super) fn new(input: &ImageInput<'a>) -> Result<Self, GltfError> {
        let bytes = input
            .bytes
            .strip_prefix(SIGNATURE)
            .ok_or_else(|| input.error("missing PNG signature"))?;
        let length = validate_chunks(bytes, input)?;
        Ok(Self {
            source: bytes,
            position: 0,
            length,
            current: SIGNATURE,
            remaining: bytes,
        })
    }
}

fn validate_chunks(mut bytes: &[u8], input: &ImageInput<'_>) -> Result<usize, GltfError> {
    let mut length = SIGNATURE.len();
    let mut idat = false;
    let mut after_idat = false;
    loop {
        let chunk =
            Chunk::split(bytes).ok_or_else(|| input.error("truncated or oversized PNG chunk"))?;
        if chunk.retained() {
            length += chunk.encoded.len();
        }
        let payload = chunk.encoded.len() - 12;
        match &chunk.kind {
            b"acTL" | b"fcTL" | b"fdAT" => return Err(input.error("animated PNG is unsupported")),
            b"IHDR" | b"PLTE" | b"tRNS" if payload > 768 => {
                return Err(input.error("oversized PNG pixel metadata"));
            }
            b"IDAT" if after_idat => return Err(input.error("nonconsecutive PNG IDAT chunks")),
            b"IDAT" => idat = true,
            b"IEND"
                if payload == 0
                    && chunk.tail.len() <= 3
                    && chunk.tail.iter().all(|&byte| byte == 0) =>
            {
                return Ok(length);
            }
            b"IEND" => return Err(input.error("invalid PNG end chunk")),
            _ if !chunk.retained() && !chunk.kind.first().is_some_and(u8::is_ascii_lowercase) => {
                return Err(input.error("unrecognized critical PNG chunk"));
            }
            _ => after_idat |= idat,
        }
        bytes = chunk.tail;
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
