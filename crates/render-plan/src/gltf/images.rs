use std::{
    collections::HashMap,
    hash::{DefaultHasher, Hash, Hasher},
};

use num_traits::ToPrimitive;

use crate::{SceneTexture, TexelFormat, TextureColorSpace, TextureHandle};

use super::{
    GltfError, GltfImages, GltfLimits, GltfOptions, GltfUndecodedTexture,
    limits::{Budget, IMAGE_SCRATCH_BYTES, TEXTURE_BYTES},
    png_stream::PixelPng,
    undecoded::UndecodedTextures,
};

pub(super) struct Textures<'a> {
    blob: &'a [u8],
    document: &'a gltf::Document,
    scratch_limit: usize,
    budget: Budget,
    record_budget: Budget,
    table: Vec<SceneTexture>,
    /// Takes the images instead of `table` when the caller asked for them undecoded.
    undecoded: Option<UndecodedTextures<'a>>,
    image_handles: HashMap<(usize, bool), TextureHandle>,
    content: HashMap<u64, Vec<TextureHandle>>,
}

impl<'a> Textures<'a> {
    pub(super) fn new(document: &'a gltf::Document, blob: &'a [u8], options: GltfOptions) -> Self {
        let limits = options.limits;
        // Each image has at most two colour spaces, plus a shared white texel.
        let record_budget = Budget::new("decoded texture records", document.images().len() * 2 + 1);
        Self {
            blob,
            document,
            scratch_limit: limits.max_image_scratch_bytes,
            budget: Budget::new(TEXTURE_BYTES, limits.max_texture_bytes),
            record_budget,
            table: Vec::new(),
            undecoded: (options.images == GltfImages::Undecoded)
                .then(|| UndecodedTextures::new(limits, record_budget)),
            image_handles: HashMap::new(),
            content: HashMap::new(),
        }
    }

    pub(super) fn into_tables(self) -> (Vec<SceneTexture>, Vec<GltfUndecodedTexture>) {
        let undecoded = self.undecoded.map(|undecoded| undecoded.table);
        (self.table, undecoded.unwrap_or_default())
    }

    pub(super) fn finish_unused(&mut self) -> Result<(), GltfError> {
        for image in self.document.images() {
            if ![false, true]
                .into_iter()
                .any(|srgb| self.image_handles.contains_key(&(image.index(), srgb)))
            {
                if self.undecoded.is_some() {
                    let (input, format) = self.source(&image)?;
                    input.check_header(format)?;
                } else {
                    self.image(&image, false)?;
                }
            }
        }
        Ok(())
    }

    pub(super) fn white(&mut self) -> Result<TextureHandle, GltfError> {
        if let Some(undecoded) = &mut self.undecoded {
            return undecoded.white();
        }
        charge_texture(&mut self.budget, 1, 1)?;
        self.insert(Rgba::white(), true)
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
        self.image_handles
            .try_reserve(1)
            .map_err(|_| self.record_budget.allocation_error())?;
        let (input, format) = self.source(image)?;
        if let Some(undecoded) = &mut self.undecoded {
            let handle = undecoded.insert(&input, format, srgb)?;
            self.image_handles.insert(key, handle);
            return Ok(handle);
        }
        if let Some(&handle) = self.image_handles.get(&(key.0, !srgb)) {
            let SceneTexture::Texels {
                width,
                height,
                bytes,
                ..
            } = self
                .table
                .get(handle.raw() as usize)
                .expect("cached image handle indexes the decoded texture table")
            else {
                unreachable!("cached images are inserted as decoded texels");
            };
            let size = charge_texture(&mut self.budget, *width, *height)?;
            let base = image_len(*width, *height, 4)
                .expect("charged mip chain includes a representable base level");
            let mut base_bytes = self.budget.capacity(size)?;
            base_bytes.extend_from_slice(
                bytes
                    .get(..base)
                    .expect("cached mip chain contains its base level"),
            );
            let decoded = Rgba {
                width: *width,
                height: *height,
                bytes: base_bytes,
            };
            let handle = self.insert(decoded, srgb)?;
            self.image_handles.insert(key, handle);
            return Ok(handle);
        }
        let rgba = input.decode(format, &mut self.budget, self.scratch_limit)?;
        let handle = self.insert(rgba, srgb)?;
        self.image_handles.insert(key, handle);
        Ok(handle)
    }

    fn source(&self, image: &gltf::Image<'_>) -> Result<(ImageInput<'a>, ImageFormat), GltfError> {
        let gltf::image::Source::View { view, mime_type } = image.source() else {
            unreachable!("URI image passed document validation");
        };
        let bytes = self
            .blob
            .get(view.offset()..)
            .and_then(|bytes| bytes.get(..view.length()))
            .ok_or_else(|| GltfError::invalid("image buffer view exceeds the BIN chunk"))?;
        let format = match mime_type {
            "image/png" => ImageFormat::Png,
            "image/jpeg" => ImageFormat::Jpeg,
            "image/ktx2" => return Err(GltfError::unsupported("KTX2 images")),
            mime => return Err(GltfError::Unsupported(format!("image type {mime}"))),
        };
        let input = ImageInput {
            index: image.index(),
            bytes,
        };
        Ok((input, format))
    }

    fn insert(&mut self, rgba: Rgba, srgb: bool) -> Result<TextureHandle, GltfError> {
        let mut hash = DefaultHasher::new();
        srgb.hash(&mut hash);
        rgba.width.hash(&mut hash);
        rgba.height.hash(&mut hash);
        rgba.bytes.hash(&mut hash);
        self.content
            .try_reserve(1)
            .map_err(|_| self.record_budget.allocation_error())?;
        let bucket = self.content.entry(hash.finish()).or_default();
        let color_space = color_space(srgb);
        if let Some(&existing) = bucket.iter().find(|h| {
            matches!(self.table.get(h.raw() as usize), Some(SceneTexture::Texels { width, height, bytes, color_space: space, .. })
                if *width == rgba.width && *height == rgba.height && *space == color_space && bytes.starts_with(&rgba.bytes))
        }) {
            return Ok(existing);
        }
        let handle = next_handle(self.table.len());
        self.record_budget.reserve(&mut self.table, 1)?;
        self.record_budget.reserve(bucket, 1)?;
        self.table.push(rgba.with_mips(color_space));
        bucket.push(handle);
        Ok(handle)
    }
}

pub(super) fn next_handle(records: usize) -> TextureHandle {
    TextureHandle::from_raw(u32::try_from(records).expect(
        "each admitted JSON image yields at most two texture records plus one shared white texture",
    ))
}

pub(super) fn color_space(srgb: bool) -> TextureColorSpace {
    if srgb {
        TextureColorSpace::Srgb
    } else {
        TextureColorSpace::Linear
    }
}

pub(super) fn white_texture() -> SceneTexture {
    Rgba::white().with_mips(TextureColorSpace::Srgb)
}

#[cfg(test)]
mod decoder_panic_tests {
    use super::*;

    #[test]
    fn real_jpeg_decode_path_converts_a_decoder_panic_into_a_typed_error() {
        let input = ImageInput {
            index: 3,
            bytes: include_bytes!("test-wide.jpg"),
        };
        let mut budget = Budget::new(TEXTURE_BYTES, GltfLimits::default().max_texture_bytes);
        assert!(matches!(
            input.decode_jpeg_with(
                &mut budget,
                GltfLimits::default().max_image_scratch_bytes,
                |_| panic!("simulated decoder panic")
            ),
            Err(GltfError::JpegDecoderPanic { index: 3 })
        ));
    }
}

struct Rgba {
    width: u32,
    height: u32,
    bytes: Vec<u8>,
}

impl Rgba {
    fn white() -> Self {
        Self {
            width: 1,
            height: 1,
            bytes: vec![255; 4],
        }
    }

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
                    let source = bytes
                        .get(start..end)
                        .expect("mip source is the previous level already in the chain");
                    let pixel = average(source, w, xs, ys, srgb.then_some(&linear));
                    assert!(
                        bytes.capacity() - bytes.len() >= pixel.len(),
                        "the full mip chain was reserved before decode"
                    );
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
                let v = *bytes
                    .get(offset + c)
                    .expect("mip footprint samples inside the previous RGBA level");
                let value = if let Some(table) = linear.filter(|_| c < 3) {
                    table[usize::from(v)]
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
            .filter(|&n| isize::try_from(n).is_ok())
            .ok_or_else(|| budget.error())?;
        if w == 1 && h == 1 {
            budget.charge(total)?;
            return Ok(total);
        }
        (w, h) = ((w / 2).max(1), (h / 2).max(1));
    }
}

#[derive(Clone, Copy, Debug)]
pub(super) enum ImageFormat {
    Png,
    Jpeg,
}

pub(super) struct ImageInput<'a> {
    pub(super) index: usize,
    pub(super) bytes: &'a [u8],
}

impl ImageInput<'_> {
    pub(super) fn error(&self, reason: &(impl ToString + ?Sized)) -> GltfError {
        GltfError::Image {
            index: self.index,
            reason: reason.to_string(),
        }
    }

    pub(super) fn unsupported(&self, coding: &str) -> GltfError {
        GltfError::Unsupported(format!("image {}: {coding}", self.index))
    }

    /// Checks what can be checked without decoding pixels.
    pub(super) fn check_header(&self, format: ImageFormat) -> Result<(), GltfError> {
        match format {
            ImageFormat::Png => self.png_header().map(drop),
            ImageFormat::Jpeg => self.jpeg_header().map(drop),
        }
    }

    /// Decodes this image alone, with its mip chain.
    pub(super) fn decode_texture(
        &self,
        format: ImageFormat,
        color_space: TextureColorSpace,
        limits: GltfLimits,
    ) -> Result<SceneTexture, GltfError> {
        let mut budget = Budget::new(TEXTURE_BYTES, limits.max_texture_bytes);
        let rgba = self.decode(format, &mut budget, limits.max_image_scratch_bytes)?;
        Ok(rgba.with_mips(color_space))
    }

    fn decode(
        &self,
        format: ImageFormat,
        budget: &mut Budget,
        scratch_limit: usize,
    ) -> Result<Rgba, GltfError> {
        match format {
            ImageFormat::Png => self.decode_png(budget, scratch_limit),
            ImageFormat::Jpeg => self.decode_jpeg(budget, scratch_limit),
        }
    }

    fn decode_png(&self, budget: &mut Budget, scratch_limit: usize) -> Result<Rgba, GltfError> {
        let header = self.png_header()?;
        let (width, height) = (header.width, header.height);
        let decoder_limit = header.decoder_limit(scratch_limit)?;
        let size = charge_texture(budget, width, height)?;
        let stream = PixelPng::new(self, &header, scratch_limit)?;
        let mut options = png::DecodeOptions::default();
        options.set_ignore_adler32(false);
        let mut decoder = png::Decoder::new_with_options(stream, options);
        if header.color != png::ColorType::Indexed {
            decoder.set_transformations(png::Transformations::normalize_to_color8());
        }
        decoder.set_limits(png::Limits {
            bytes: decoder_limit,
        });
        let mut reader = decoder
            .read_info()
            .map_err(|e| self.png_error(e, scratch_limit))?;
        let output_size = reader
            .output_buffer_size()
            .ok_or_else(|| self.error("PNG output size overflow"))?;
        let mut output = Budget::new(IMAGE_SCRATCH_BYTES, scratch_limit).capacity(output_size)?;
        output.resize(output_size, 0);
        let frame = reader
            .next_frame(&mut output)
            .map_err(|e| self.png_error(e, scratch_limit))?;
        reader
            .finish()
            .map_err(|e| self.png_error(e, scratch_limit))?;
        if (frame.width, frame.height) != (width, height) {
            return Err(self.error("PNG output does not match its header"));
        }
        let bytes = if frame.color_type == png::ColorType::Indexed {
            self.expand_palette(reader.info(), &frame, &output, size, budget)?
        } else {
            if frame.bit_depth != png::BitDepth::Eight {
                return Err(self.error("PNG decoder did not produce eight-bit colour"));
            }
            let channels = frame.color_type.samples();
            let length = image_len(width, height, channels)
                .filter(|&n| n <= output.len())
                .ok_or_else(|| self.error("PNG output byte count does not match its dimensions"))?;
            rgba_bytes(&output[..length], channels, size, budget)?
        };
        Ok(Rgba {
            width,
            height,
            bytes,
        })
    }

    fn expand_palette(
        &self,
        info: &png::Info<'_>,
        frame: &png::OutputInfo,
        pixels: &[u8],
        chain_size: usize,
        budget: &Budget,
    ) -> Result<Vec<u8>, GltfError> {
        let palette = info
            .palette
            .as_deref()
            .ok_or_else(|| self.error("missing PNG palette"))?;
        let (entries, _) = palette.as_chunks::<3>();
        let alpha = info.trns.as_deref().unwrap_or(&[]);
        let mut rgba = budget.capacity(chain_size)?;
        let depth = frame.bit_depth as usize;
        let mask = u8::MAX >> (8 - depth);
        // The decoder unfilters and deinterlaces before this pass. Each packed row
        // ends at the image width; padding is not a palette index.
        let invalid_size =
            || self.error("PNG indexed output byte count does not match its dimensions");
        let size = frame
            .line_size
            .checked_mul(frame.height as usize)
            .filter(|&size| size != 0)
            .ok_or_else(invalid_size)?;
        let pixels = pixels.get(..size).ok_or_else(invalid_size)?;
        for row in pixels.chunks_exact(frame.line_size) {
            for x in 0..frame.width as usize {
                let bit = x * depth;
                let packed = row.get(bit / 8).ok_or_else(invalid_size)?;
                let index = usize::from((packed >> (8 - depth - bit % 8)) & mask);
                let &[r, g, b] = entries.get(index).ok_or_else(|| {
                    self.error(&format!(
                        "PNG palette index {index} exceeds {} entries",
                        entries.len()
                    ))
                })?;
                rgba.extend([r, g, b, alpha.get(index).copied().unwrap_or(255)]);
            }
        }
        Ok(rgba)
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
        self.decode_jpeg_with(budget, scratch_limit, |length| {
            let mut decoder = jpeg_decoder::Decoder::new(self.bytes);
            decoder.set_max_decoding_buffer_size(length);
            decoder.decode()
        })
    }

    fn decode_jpeg_with(
        &self,
        budget: &mut Budget,
        scratch_limit: usize,
        decode: impl FnOnce(usize) -> Result<Vec<u8>, jpeg_decoder::Error>,
    ) -> Result<Rgba, GltfError> {
        let header = self.jpeg_header()?;
        header.check_scratch(self.bytes.len(), scratch_limit)?;
        let (width, height, channels) = (header.width, header.height, header.components);
        let length = image_len(width, height, channels)
            .ok_or_else(|| self.error("JPEG output size overflow"))?;
        let size = charge_texture(budget, width, height)?;
        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| decode(length)))
            .map_err(|_| GltfError::JpegDecoderPanic { index: self.index })?;
        let pixels = result.map_err(|error| match error {
            jpeg_decoder::Error::Unsupported(_) => self.unsupported(&error.to_string()),
            other => self.error(&other),
        })?;
        if pixels.len() != length {
            return Err(self.error("JPEG output byte count does not match its frame header"));
        }
        Ok(Rgba {
            width,
            height,
            bytes: rgba_bytes(&pixels, channels, size, budget)?,
        })
    }
}

fn image_len(width: u32, height: u32, channels: usize) -> Option<usize> {
    (width as usize)
        .checked_mul(height as usize)?
        .checked_mul(channels)
}

fn rgba_bytes(
    pixels: &[u8],
    channels: usize,
    chain_size: usize,
    budget: &Budget,
) -> Result<Vec<u8>, GltfError> {
    let mut bytes = budget.capacity(chain_size)?;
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
    Ok(bytes)
}
