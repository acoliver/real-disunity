//! Truevision TGA decoding into the canonical RGBA8 texture artifact.
//!
//! Supports true-colour (types 2 and 10, 24 or 32 bits per pixel) and greyscale
//! (types 3 and 11, 8 bits per pixel), uncompressed or run-length encoded.

use super::{
    TextureArtifact, TextureDescriptor, TextureError, TextureFormat, TextureSemantic,
    describe_mip_chain,
};

const TGA_HEADER_BYTES: usize = 18;
const TGA_FOOTER_BYTES: usize = 26;
const TGA_SIGNATURE: [u8; 18] = *b"TRUEVISION-XFILE.\0";
const DESCRIPTOR_RIGHT_TO_LEFT: u8 = 0x10;
const DESCRIPTOR_TOP_ORIGIN: u8 = 0x20;
const RLE_RUN_FLAG: u8 = 0x80;
const RLE_COUNT_MASK: u8 = 0x7f;
/// Largest pixel count one RLE packet can describe.
const RLE_MAX_PACKET_PIXELS: usize = 128;

#[derive(Clone, Copy)]
enum SourcePixel {
    Bgr24,
    Bgra32,
    Grey8,
}

impl SourcePixel {
    const fn bytes(self) -> usize {
        match self {
            Self::Bgr24 => 3,
            Self::Bgra32 => 4,
            Self::Grey8 => 1,
        }
    }

    /// `source` must hold exactly [`Self::bytes`] bytes.
    fn to_rgba(self, source: &[u8]) -> [u8; 4] {
        match self {
            Self::Bgr24 => [source[2], source[1], source[0], 255],
            Self::Bgra32 => [source[2], source[1], source[0], source[3]],
            Self::Grey8 => [source[0], source[0], source[0], 255],
        }
    }
}

struct TgaHeader {
    id_length: usize,
    color_map_bytes: usize,
    run_length_encoded: bool,
    pixel: SourcePixel,
    width: usize,
    height: usize,
    top_origin: bool,
    right_to_left: bool,
}

impl TgaHeader {
    fn parse(bytes: &[u8]) -> Result<Self, TextureError> {
        let header = bytes
            .get(..TGA_HEADER_BYTES)
            .ok_or(TextureError::TgaTruncatedHeader)?;
        let color_map_type = header[1];
        let image_type = header[2];
        let (run_length_encoded, grey) = match image_type {
            2 => (false, false),
            10 => (true, false),
            3 => (false, true),
            11 => (true, true),
            1 | 9 | 32 | 33 => return Err(TextureError::TgaColorMapped(image_type)),
            _ => return Err(TextureError::TgaUnsupportedImageType(image_type)),
        };
        let color_map_bytes = match color_map_type {
            0 => 0,
            1 => {
                let entries = usize::from(u16::from_le_bytes([header[5], header[6]]));
                entries * usize::from(header[7]).div_ceil(8)
            }
            other => return Err(TextureError::TgaInvalidColorMapType(other)),
        };
        let bits = header[16];
        let pixel = match (grey, bits) {
            (false, 24) => SourcePixel::Bgr24,
            (false, 32) => SourcePixel::Bgra32,
            (true, 8) => SourcePixel::Grey8,
            _ => {
                return Err(TextureError::TgaUnsupportedBitsPerPixel {
                    image_type,
                    bits_per_pixel: bits,
                });
            }
        };
        let width = usize::from(u16::from_le_bytes([header[12], header[13]]));
        let height = usize::from(u16::from_le_bytes([header[14], header[15]]));
        if width == 0 || height == 0 {
            return Err(TextureError::TgaZeroDimensions);
        }
        Ok(Self {
            id_length: usize::from(header[0]),
            color_map_bytes,
            run_length_encoded,
            pixel,
            width,
            height,
            top_origin: header[17] & DESCRIPTOR_TOP_ORIGIN != 0,
            right_to_left: header[17] & DESCRIPTOR_RIGHT_TO_LEFT != 0,
        })
    }

    fn pixel_count(&self) -> Result<usize, TextureError> {
        self.width
            .checked_mul(self.height)
            .ok_or(TextureError::SizeOverflow)
    }

    /// Fewest encoded bytes that can describe the whole image; checked before any
    /// output buffer is allocated so a hostile header cannot demand more memory
    /// than the input can justify.
    fn min_encoded_bytes(&self, pixels: usize) -> Result<usize, TextureError> {
        let pixel_bytes = self.pixel.bytes();
        if self.run_length_encoded {
            pixels
                .div_ceil(RLE_MAX_PACKET_PIXELS)
                .checked_mul(1 + pixel_bytes)
                .ok_or(TextureError::SizeOverflow)
        } else {
            pixels
                .checked_mul(pixel_bytes)
                .ok_or(TextureError::SizeOverflow)
        }
    }
}

/// Output image in top-left, left-to-right order; pixels arrive in file order.
struct Canvas {
    rgba: Vec<u8>,
    width: usize,
    height: usize,
    top_origin: bool,
    right_to_left: bool,
}

impl Canvas {
    fn new(header: &TgaHeader, pixels: usize) -> Result<Self, TextureError> {
        let bytes = pixels.checked_mul(4).ok_or(TextureError::SizeOverflow)?;
        Ok(Self {
            rgba: vec![0; bytes],
            width: header.width,
            height: header.height,
            top_origin: header.top_origin,
            right_to_left: header.right_to_left,
        })
    }

    fn put(&mut self, file_index: usize, rgba: [u8; 4]) {
        let file_row = file_index / self.width;
        let file_column = file_index % self.width;
        let row = if self.top_origin {
            file_row
        } else {
            self.height - 1 - file_row
        };
        let column = if self.right_to_left {
            self.width - 1 - file_column
        } else {
            file_column
        };
        let offset = (row * self.width + column) * 4;
        self.rgba[offset..offset + 4].copy_from_slice(&rgba);
    }
}

/// Decodes the pixel stream into `canvas`, returning the number of bytes consumed.
fn decode_pixels(
    data: &[u8],
    header: &TgaHeader,
    pixels: usize,
    canvas: &mut Canvas,
) -> Result<usize, TextureError> {
    let pixel_bytes = header.pixel.bytes();
    if !header.run_length_encoded {
        let used = pixels * pixel_bytes;
        let raw = data
            .get(..used)
            .ok_or(TextureError::TgaTruncatedPixelData)?;
        for (index, source) in raw.chunks_exact(pixel_bytes).enumerate() {
            canvas.put(index, header.pixel.to_rgba(source));
        }
        return Ok(used);
    }
    let mut position = 0_usize;
    let mut index = 0_usize;
    while index < pixels {
        let packet = *data
            .get(position)
            .ok_or(TextureError::TgaTruncatedPixelData)?;
        position += 1;
        let count = usize::from(packet & RLE_COUNT_MASK) + 1;
        if count > pixels - index {
            return Err(TextureError::TgaRlePacketOverrun);
        }
        if packet & RLE_RUN_FLAG != 0 {
            let source = data
                .get(position..position + pixel_bytes)
                .ok_or(TextureError::TgaTruncatedPixelData)?;
            position += pixel_bytes;
            let rgba = header.pixel.to_rgba(source);
            for offset in 0..count {
                canvas.put(index + offset, rgba);
            }
        } else {
            let raw_bytes = count * pixel_bytes;
            let raw = data
                .get(position..position + raw_bytes)
                .ok_or(TextureError::TgaTruncatedPixelData)?;
            position += raw_bytes;
            for (offset, source) in raw.chunks_exact(pixel_bytes).enumerate() {
                canvas.put(index + offset, header.pixel.to_rgba(source));
            }
        }
        index += count;
    }
    Ok(position)
}

/// Accepts nothing after the pixel data except a TGA 2.0 footer, optionally
/// preceded by the extension and developer areas it points at.
fn check_trailer(bytes: &[u8], pixel_end: usize) -> Result<(), TextureError> {
    let trailer = &bytes[pixel_end..];
    if trailer.is_empty() {
        return Ok(());
    }
    let footer_start = bytes.len().saturating_sub(TGA_FOOTER_BYTES);
    let has_footer = footer_start >= pixel_end && bytes[footer_start + 8..] == TGA_SIGNATURE;
    if !has_footer {
        return Err(TextureError::TgaTrailingData(trailer.len()));
    }
    let offsets = [footer_start, footer_start + 4]
        .map(|at| u32::from_le_bytes([bytes[at], bytes[at + 1], bytes[at + 2], bytes[at + 3]]));
    let mut first_area: Option<usize> = None;
    for offset in offsets.into_iter().filter(|offset| *offset != 0) {
        let offset = usize::try_from(offset).map_err(|_| TextureError::TgaInvalidFooter)?;
        if offset < pixel_end || offset >= footer_start {
            return Err(TextureError::TgaInvalidFooter);
        }
        first_area = Some(first_area.map_or(offset, |first| first.min(offset)));
    }
    let area_length = footer_start - pixel_end;
    match first_area {
        None if area_length == 0 => Ok(()),
        Some(first) if first == pixel_end => Ok(()),
        _ => Err(TextureError::TgaTrailingData(area_length)),
    }
}

impl TextureArtifact {
    /// Decodes an uncompressed or RLE true-colour or greyscale TGA into one RGBA8 mip.
    /// Colour semantics produce an sRGB format, all others a linear one.
    pub fn from_tga(bytes: &[u8], semantic: TextureSemantic) -> Result<Self, TextureError> {
        let header = TgaHeader::parse(bytes)?;
        let data_start = TGA_HEADER_BYTES
            .checked_add(header.id_length)
            .and_then(|end| end.checked_add(header.color_map_bytes))
            .ok_or(TextureError::SizeOverflow)?;
        let data = bytes
            .get(data_start..)
            .ok_or(TextureError::TgaTruncatedHeader)?;
        let pixels = header.pixel_count()?;
        if data.len() < header.min_encoded_bytes(pixels)? {
            return Err(TextureError::TgaTruncatedPixelData);
        }
        let mut canvas = Canvas::new(&header, pixels)?;
        let consumed = decode_pixels(data, &header, pixels, &mut canvas)?;
        check_trailer(bytes, data_start + consumed)?;

        let format = if semantic == TextureSemantic::Color {
            TextureFormat::R8g8b8a8UnormSrgb
        } else {
            TextureFormat::R8g8b8a8Unorm
        };
        let width = u32::try_from(header.width).map_err(|_| TextureError::SizeOverflow)?;
        let height = u32::try_from(header.height).map_err(|_| TextureError::SizeOverflow)?;
        let (mips, _) = describe_mip_chain(format, width, height, 1)?;
        let artifact = Self {
            descriptor: TextureDescriptor {
                width,
                height,
                mip_count: 1,
                array_layers: 1,
                format,
                semantic,
            },
            mips,
            payload: canvas.rgba,
        };
        artifact.validate()?;
        Ok(artifact)
    }
}
