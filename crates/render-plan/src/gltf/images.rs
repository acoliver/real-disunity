use std::{
    collections::HashMap,
    hash::{DefaultHasher, Hash, Hasher},
    io::Cursor,
};

use num_traits::ToPrimitive;

use crate::{SceneTexture, TexelFormat, TextureColorSpace, TextureHandle};

use super::{
    GltfError,
    limits::{Budget, TEXTURE_BYTES},
};

const DECODER_SCRATCH_LIMIT: usize = 256 * 1024 * 1024;

pub(super) struct Textures<'a> {
    blob: &'a [u8],
    budget: Budget,
    pub(super) table: Vec<SceneTexture>,
    image_handles: HashMap<(usize, bool), TextureHandle>,
    content: HashMap<u64, Vec<TextureHandle>>,
}

impl<'a> Textures<'a> {
    pub(super) fn new(blob: &'a [u8], max_texture_bytes: usize) -> Self {
        Self {
            blob,
            budget: Budget::new(TEXTURE_BYTES, max_texture_bytes),
            table: Vec::new(),
            image_handles: HashMap::new(),
            content: HashMap::new(),
        }
    }

    pub(super) fn finish_unused(&mut self, document: &gltf::Document) -> Result<(), GltfError> {
        for image in document.images() {
            if ![false, true]
                .into_iter()
                .any(|srgb| self.image_handles.contains_key(&(image.index(), srgb)))
            {
                self.image(&image, false)?;
            }
        }
        Ok(())
    }

    pub(super) fn white(&mut self) -> Result<TextureHandle, GltfError> {
        let size = charge_texture(&mut self.budget, 1, 1)?;
        self.insert(
            Rgba {
                width: 1,
                height: 1,
                bytes: vec![255; 4],
            },
            true,
            size,
        )
    }

    pub(super) fn image(
        &mut self,
        image: &gltf::Image<'_>,
        srgb: bool,
    ) -> Result<TextureHandle, GltfError> {
        let key = (image.index(), srgb);
        if let Some(&handle) = self.image_handles.get(&key) {
            return Ok(handle);
        }
        if let Some(&handle) = self.image_handles.get(&(key.0, !srgb)) {
            let SceneTexture::Texels {
                width,
                height,
                bytes,
                ..
            } = &self.table[handle.raw() as usize]
            else {
                unreachable!("decoded table only contains texels");
            };
            let size = charge_texture(&mut self.budget, *width, *height)?;
            let decoded = Rgba {
                width: *width,
                height: *height,
                bytes: bytes[..(*width as usize * *height as usize * 4)].to_vec(),
            };
            let handle = self.insert(decoded, srgb, size)?;
            self.image_handles.insert(key, handle);
            return Ok(handle);
        }
        let (mime, view) = match image.source() {
            gltf::image::Source::View { view, mime_type } => (mime_type, view),
            gltf::image::Source::Uri { .. } => return Err(GltfError::unsupported("URI images")),
        };
        let bytes = &self.blob[view.offset()..view.offset() + view.length()];
        let info = ImageInput {
            index: image.index(),
            bytes,
        };
        let (rgba, size) = match mime {
            "image/png" => info.decode_png(&mut self.budget),
            "image/jpeg" => info.decode_jpeg(&mut self.budget),
            "image/ktx2" => return Err(GltfError::unsupported("KTX2 images")),
            mime => return Err(GltfError::Unsupported(format!("image type {mime}"))),
        }?;
        let handle = self.insert(rgba, srgb, size)?;
        self.image_handles.insert(key, handle);
        Ok(handle)
    }

    fn insert(&mut self, rgba: Rgba, srgb: bool, size: usize) -> Result<TextureHandle, GltfError> {
        let mut hash = DefaultHasher::new();
        srgb.hash(&mut hash);
        rgba.width.hash(&mut hash);
        rgba.height.hash(&mut hash);
        rgba.bytes.hash(&mut hash);
        let bucket = self.content.entry(hash.finish()).or_default();
        let color_space = if srgb {
            TextureColorSpace::Srgb
        } else {
            TextureColorSpace::Linear
        };
        if let Some(&existing) = bucket.iter().find(|h| {
            matches!(&self.table[h.raw() as usize], SceneTexture::Texels { width, height, bytes, color_space: space, .. }
                if *width == rgba.width && *height == rgba.height && *space == color_space && bytes.starts_with(&rgba.bytes))
        }) {
            return Ok(existing);
        }
        let handle = TextureHandle::from_raw(
            u32::try_from(self.table.len()).map_err(|_| GltfError::invalid("too many textures"))?,
        );
        self.table.push(rgba.with_mips(color_space, size));
        bucket.push(handle);
        Ok(handle)
    }
}

struct Rgba {
    width: u32,
    height: u32,
    bytes: Vec<u8>,
}

impl Rgba {
    fn with_mips(self, color_space: TextureColorSpace, size: usize) -> SceneTexture {
        let Self {
            width,
            height,
            mut bytes,
        } = self;
        bytes.reserve_exact(size - bytes.len());
        let [mut w, mut h] = [width as usize, height as usize];
        let mut mips = 1;
        let mut start = 0;
        let srgb = color_space == TextureColorSpace::Srgb;
        let linear: [f32; 256] = std::array::from_fn(|v| {
            let x = f32::from(u8::try_from(v).expect("table indexes a byte")) / 255.0;
            if x <= 0.04045 {
                x / 12.92
            } else {
                ((x + 0.055) / 1.055).powf(2.4)
            }
        });
        while w > 1 || h > 1 {
            let [nw, nh] = [(w / 2).max(1), (h / 2).max(1)];
            let end = bytes.len();
            for y in 0..nh {
                for x in 0..nw {
                    let xs = Footprint::new(x, w, nw);
                    let ys = Footprint::new(y, h, nh);
                    let pixel = average(&bytes[start..end], w, xs, ys, srgb.then_some(&linear));
                    bytes.extend(pixel);
                }
            }
            start = end;
            [w, h] = [nw, nh];
            mips += 1;
        }
        SceneTexture::Texels {
            width,
            height,
            mips,
            color_space,
            format: TexelFormat::Rgba8Unorm,
            bytes: bytes.into_boxed_slice(),
        }
    }
}

// In units of 1/dst texels, footprint boundaries and overlaps are exact integers.
#[derive(Clone, Copy)]
struct Footprint {
    start: u64,
    end: u64,
    dst: u64,
}

impl Footprint {
    fn new(index: usize, src: usize, dst: usize) -> Self {
        let start = index as u64 * src as u64;
        Self {
            start,
            end: start + src as u64,
            dst: dst as u64,
        }
    }

    fn weights(self) -> impl Iterator<Item = (usize, f32)> {
        (self.start / self.dst..self.end.div_ceil(self.dst)).map(move |texel| {
            let lo = self.start.max(texel * self.dst);
            let hi = self.end.min((texel + 1) * self.dst);
            let weight = (hi - lo).to_f32().expect("overlap fits f32")
                / (self.end - self.start)
                    .to_f32()
                    .expect("footprint fits f32");
            (
                usize::try_from(texel).expect("texel index within source width"),
                weight,
            )
        })
    }
}

fn average(
    bytes: &[u8],
    width: usize,
    xs: Footprint,
    ys: Footprint,
    linear: Option<&[f32; 256]>,
) -> [u8; 4] {
    let mut sums = [0.0; 4];
    for (y, wy) in ys.weights() {
        for (x, wx) in xs.weights() {
            let offset = 4 * (y * width + x);
            for (c, sum) in sums.iter_mut().enumerate() {
                let v = bytes[offset + c];
                let value = if let Some(table) = linear.filter(|_| c < 3) {
                    table[v as usize]
                } else {
                    f32::from(v) / 255.0
                };
                *sum += value * wx * wy;
            }
        }
    }
    std::array::from_fn(|c| {
        let value = sums[c];
        let encoded = if c == 3 || linear.is_none() {
            value
        } else if value <= 0.003_130_8 {
            value * 12.92
        } else {
            1.055 * value.powf(1.0 / 2.4) - 0.055
        };
        (encoded * 255.0)
            .round()
            .to_u8()
            .expect("mip filter stays in byte range")
    })
}

fn charge_texture(budget: &mut Budget, width: u32, height: u32) -> Result<usize, GltfError> {
    if width == 0 || height == 0 {
        return Err(GltfError::invalid("empty image dimensions"));
    }
    let (mut w, mut h) = (width as usize, height as usize);
    let mut total = 0_usize;
    loop {
        total = w
            .checked_mul(h)
            .and_then(|n| n.checked_mul(4))
            .and_then(|n| n.checked_add(total))
            .ok_or_else(|| budget.error())?;
        if w == 1 && h == 1 {
            budget.charge(total)?;
            return Ok(total);
        }
        (w, h) = ((w / 2).max(1), (h / 2).max(1));
    }
}

struct ImageInput<'a> {
    index: usize,
    bytes: &'a [u8],
}

impl ImageInput<'_> {
    fn error(&self, reason: &(impl ToString + ?Sized)) -> GltfError {
        GltfError::Image {
            index: self.index,
            reason: reason.to_string(),
        }
    }

    fn decode_png(&self, budget: &mut Budget) -> Result<(Rgba, usize), GltfError> {
        let mut decoder = png::Decoder::new(Cursor::new(self.bytes));
        decoder.set_transformations(png::Transformations::normalize_to_color8());
        decoder.set_limits(png::Limits {
            bytes: DECODER_SCRATCH_LIMIT,
        });
        let header = decoder.read_header_info().map_err(|e| self.error(&e))?;
        let (width, height) = (header.width, header.height);
        let size = charge_texture(budget, width, height)?;
        let mut reader = decoder.read_info().map_err(|e| self.error(&e))?;
        let output_size = reader
            .output_buffer_size()
            .ok_or_else(|| self.error("PNG output size overflow"))?;
        let mut output = vec![0; output_size];
        let frame = reader.next_frame(&mut output).map_err(|e| self.error(&e))?;
        if (frame.width, frame.height) != (width, height) {
            return Err(self.error("PNG first frame does not cover the declared image"));
        }
        output.truncate(frame.buffer_size());
        let bytes = match frame.color_type {
            png::ColorType::Grayscale => gray_rgba(output),
            png::ColorType::GrayscaleAlpha => output
                .chunks_exact(2)
                .flat_map(|p| [p[0], p[0], p[0], p[1]])
                .collect(),
            png::ColorType::Rgb => rgb_rgba(&output),
            png::ColorType::Rgba => output,
            png::ColorType::Indexed => {
                return Err(self.error("PNG decoder did not expand the palette"));
            }
        };
        Ok((
            Rgba {
                width,
                height,
                bytes,
            },
            size,
        ))
    }

    fn decode_jpeg(&self, budget: &mut Budget) -> Result<(Rgba, usize), GltfError> {
        use jpeg_decoder::PixelFormat;
        let mut decoder = jpeg_decoder::Decoder::new(self.bytes);
        decoder.set_max_decoding_buffer_size(DECODER_SCRATCH_LIMIT);
        decoder.read_info().map_err(|e| self.error(&e))?;
        let info = decoder
            .info()
            .ok_or_else(|| self.error("missing JPEG header"))?;
        let (width, height) = (u32::from(info.width), u32::from(info.height));
        let size = charge_texture(budget, width, height)?;
        let pixels = decoder.decode().map_err(|e| self.error(&e))?;
        let bytes = match info.pixel_format {
            PixelFormat::L8 => gray_rgba(pixels),
            PixelFormat::RGB24 => rgb_rgba(&pixels),
            _ => return Err(self.error("glTF JPEG must be 8-bit RGB or grayscale")),
        };
        Ok((
            Rgba {
                width,
                height,
                bytes,
            },
            size,
        ))
    }
}

fn gray_rgba(pixels: Vec<u8>) -> Vec<u8> {
    pixels.into_iter().flat_map(|v| [v, v, v, 255]).collect()
}

fn rgb_rgba(pixels: &[u8]) -> Vec<u8> {
    pixels
        .chunks_exact(3)
        .flat_map(|p| [p[0], p[1], p[2], 255])
        .collect()
}
