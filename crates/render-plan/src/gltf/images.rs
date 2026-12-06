use std::{
    collections::HashMap,
    hash::{DefaultHasher, Hash, Hasher},
    io::Cursor,
};

use num_traits::ToPrimitive;

use crate::{SceneTexture, TexelFormat, TextureColorSpace, TextureHandle};

use super::{
    GltfError, GltfLimits,
    image_headers::png_scratch,
    limits::{Budget, IMAGE_SCRATCH_BYTES, TEXTURE_BYTES},
};

pub(super) struct Textures<'a> {
    blob: &'a [u8],
    document: &'a gltf::Document,
    scratch_limit: usize,
    budget: Budget,
    pub(super) table: Vec<SceneTexture>,
    image_handles: HashMap<(usize, bool), TextureHandle>,
    content: HashMap<u64, Vec<TextureHandle>>,
}

impl<'a> Textures<'a> {
    pub(super) fn new(document: &'a gltf::Document, blob: &'a [u8], limits: GltfLimits) -> Self {
        Self {
            blob,
            document,
            scratch_limit: limits.max_image_scratch_bytes,
            budget: Budget::new(TEXTURE_BYTES, limits.max_texture_bytes),
            table: Vec::new(),
            image_handles: HashMap::new(),
            content: HashMap::new(),
        }
    }

    pub(super) fn finish_unused(&mut self) -> Result<(), GltfError> {
        for image in self.document.images() {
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
        charge_texture(&mut self.budget, 1, 1)?;
        self.insert(
            Rgba {
                width: 1,
                height: 1,
                bytes: vec![255; 4],
            },
            true,
        )
    }

    pub(super) fn texture(&mut self, index: usize, srgb: bool) -> Result<TextureHandle, GltfError> {
        let image = self
            .document
            .as_json()
            .textures
            .get(index)
            .and_then(|texture| self.document.images().nth(texture.source.value()))
            .ok_or_else(|| {
                GltfError::Invalid(format!(
                    "texture source for texture {index} is missing or invalid"
                ))
            })?;
        self.image(&image, srgb)
    }

    fn image(&mut self, image: &gltf::Image<'_>, srgb: bool) -> Result<TextureHandle, GltfError> {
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
            let base = image_len(*width, *height, 4).ok_or_else(|| self.budget.error())?;
            let mut base_bytes = Vec::with_capacity(size);
            base_bytes.extend_from_slice(&bytes[..base]);
            let decoded = Rgba {
                width: *width,
                height: *height,
                bytes: base_bytes,
            };
            let handle = self.insert(decoded, srgb)?;
            self.image_handles.insert(key, handle);
            return Ok(handle);
        }
        let (mime, view) = match image.source() {
            gltf::image::Source::View { view, mime_type } => (mime_type, view),
            gltf::image::Source::Uri { .. } => return Err(GltfError::unsupported("URI images")),
        };
        let bytes = self
            .blob
            .get(view.offset()..)
            .and_then(|bytes| bytes.get(..view.length()))
            .ok_or_else(|| GltfError::invalid("image buffer view exceeds the BIN chunk"))?;
        let info = ImageInput {
            index: image.index(),
            bytes,
        };
        let rgba = match mime {
            "image/png" => info.decode_png(&mut self.budget, self.scratch_limit),
            "image/jpeg" => info.decode_jpeg(&mut self.budget, self.scratch_limit),
            "image/ktx2" => return Err(GltfError::unsupported("KTX2 images")),
            mime => return Err(GltfError::Unsupported(format!("image type {mime}"))),
        }?;
        let handle = self.insert(rgba, srgb)?;
        self.image_handles.insert(key, handle);
        Ok(handle)
    }

    fn insert(&mut self, rgba: Rgba, srgb: bool) -> Result<TextureHandle, GltfError> {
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
        self.table.push(rgba.with_mips(color_space));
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
    fn with_mips(self, color_space: TextureColorSpace) -> SceneTexture {
        let Self {
            width,
            height,
            mut bytes,
        } = self;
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

pub(super) struct ImageInput<'a> {
    index: usize,
    pub(super) bytes: &'a [u8],
}

impl ImageInput<'_> {
    pub(super) fn error(&self, reason: &(impl ToString + ?Sized)) -> GltfError {
        GltfError::Image {
            index: self.index,
            reason: reason.to_string(),
        }
    }

    fn decode_png(&self, budget: &mut Budget, scratch_limit: usize) -> Result<Rgba, GltfError> {
        let mut decoder = png::Decoder::new(Cursor::new(self.bytes));
        decoder.set_transformations(png::Transformations::normalize_to_color8());
        decoder.set_ignore_text_chunk(true);
        decoder.set_ignore_iccp_chunk(true);
        let header = decoder.read_header_info().map_err(|e| self.error(&e))?;
        let (width, height) = (header.width, header.height);
        let decoder_limit = png_scratch(header, scratch_limit)?;
        let size = charge_texture(budget, width, height)?;
        self.reject_png_animation()?;
        decoder.set_limits(png::Limits {
            bytes: decoder_limit,
        });
        let mut reader = decoder
            .read_info()
            .map_err(|e| self.png_error(e, scratch_limit))?;
        let output_size = reader
            .output_buffer_size()
            .ok_or_else(|| self.error("PNG output size overflow"))?;
        let mut output = vec![0; output_size];
        let frame = reader
            .next_frame(&mut output)
            .map_err(|e| self.png_error(e, scratch_limit))?;
        reader
            .finish()
            .map_err(|e| self.png_error(e, scratch_limit))?;
        if (frame.width, frame.height, frame.bit_depth) != (width, height, png::BitDepth::Eight) {
            return Err(self.error("PNG output does not match its header"));
        }
        let channels = match frame.color_type {
            png::ColorType::Indexed => {
                return Err(self.error("PNG decoder did not expand the palette"));
            }
            color => color.samples(),
        };
        let length = image_len(width, height, channels)
            .filter(|&n| n <= output.len())
            .ok_or_else(|| self.error("PNG output byte count does not match its dimensions"))?;
        Ok(Rgba {
            width,
            height,
            bytes: rgba_bytes(&output[..length], channels, size),
        })
    }

    fn png_error(&self, error: png::DecodingError, limit: usize) -> GltfError {
        match error {
            png::DecodingError::LimitsExceeded => GltfError::Limit {
                resource: IMAGE_SCRATCH_BYTES,
                limit,
            },
            other => self.error(&other),
        }
    }

    fn decode_jpeg(&self, budget: &mut Budget, scratch_limit: usize) -> Result<Rgba, GltfError> {
        let header = self.jpeg_header()?;
        header.check_scratch(self.bytes.len(), scratch_limit)?;
        let (width, height, channels) = (header.width, header.height, header.components);
        let length = image_len(width, height, channels)
            .ok_or_else(|| self.error("JPEG output size overflow"))?;
        let size = charge_texture(budget, width, height)?;
        let mut decoder = jpeg_decoder::Decoder::new(self.bytes);
        decoder.set_max_decoding_buffer_size(length);
        // The dependency still has assertions on malformed scan and colour data.
        let pixels =
            std::panic::catch_unwind(std::panic::AssertUnwindSafe(move || decoder.decode()))
                .map_err(|_| self.error("JPEG decoder rejected malformed data"))?
                .map_err(|e| self.error(&e))?;
        if pixels.len() != length {
            return Err(self.error("JPEG output byte count does not match its frame header"));
        }
        Ok(Rgba {
            width,
            height,
            bytes: rgba_bytes(&pixels, channels, size),
        })
    }
}

fn image_len(width: u32, height: u32, channels: usize) -> Option<usize> {
    (width as usize)
        .checked_mul(height as usize)?
        .checked_mul(channels)
}

fn rgba_bytes(pixels: &[u8], channels: usize, chain_size: usize) -> Vec<u8> {
    let mut bytes = Vec::with_capacity(chain_size);
    match channels {
        1 => bytes.extend(pixels.iter().flat_map(|&v| [v, v, v, 255])),
        2 => bytes.extend(
            pixels
                .as_chunks::<2>()
                .0
                .iter()
                .flat_map(|&[v, a]| [v, v, v, a]),
        ),
        3 => bytes.extend(
            pixels
                .as_chunks::<3>()
                .0
                .iter()
                .flat_map(|&[r, g, b]| [r, g, b, 255]),
        ),
        4 => bytes.extend_from_slice(pixels),
        _ => unreachable!("the decoder produces one to four channels"),
    }
    bytes
}
