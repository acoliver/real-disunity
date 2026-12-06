use std::io::{self, Read};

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
    current: &'a [u8],
    remaining: &'a [u8],
}

impl<'a> PixelPng<'a> {
    pub(super) fn new(input: &ImageInput<'a>) -> Result<Self, GltfError> {
        let bytes = input
            .bytes
            .strip_prefix(SIGNATURE)
            .ok_or_else(|| input.error("missing PNG signature"))?;
        validate_chunks(bytes, input)?;
        Ok(Self {
            current: SIGNATURE,
            remaining: bytes,
        })
    }
}

fn validate_chunks(mut bytes: &[u8], input: &ImageInput<'_>) -> Result<(), GltfError> {
    let mut idat = false;
    let mut after_idat = false;
    loop {
        let chunk =
            Chunk::split(bytes).ok_or_else(|| input.error("truncated or oversized PNG chunk"))?;
        let payload = chunk.encoded.len() - 12;
        match &chunk.kind {
            b"acTL" | b"fcTL" | b"fdAT" => return Err(input.error("animated PNG is unsupported")),
            b"IHDR" | b"PLTE" | b"tRNS" if payload > 768 => {
                return Err(input.error("oversized PNG pixel metadata"));
            }
            b"IDAT" if after_idat => return Err(input.error("nonconsecutive PNG IDAT chunks")),
            b"IDAT" => idat = true,
            b"IEND" if payload == 0 && chunk.tail.is_empty() => return Ok(()),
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
        while self.current.is_empty() && !self.remaining.is_empty() {
            let chunk = Chunk::split(self.remaining).ok_or(io::ErrorKind::InvalidData)?;
            self.remaining = chunk.tail;
            if chunk.retained() {
                self.current = chunk.encoded;
            }
        }
        self.current.read(buffer)
    }
}
