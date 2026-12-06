use std::{
    collections::HashMap,
    hash::{DefaultHasher, Hash, Hasher},
    io::Cursor,
};

use num_traits::ToPrimitive;

use crate::{SceneTexture, TexelFormat, TextureColorSpace, TextureHandle};

use super::GltfError;

const DECODE_LIMIT: usize = 256 * 1024 * 1024;

pub(super) struct Textures<'a> {
    blob: &'a [u8],
    pub(super) table: Vec<SceneTexture>,
    image_handles: HashMap<(usize, bool), TextureHandle>,
    content: HashMap<u64, Vec<TextureHandle>>,
}

impl<'a> Textures<'a> {
    pub(super) fn new(blob: &'a [u8]) -> Self {
        Self {
            blob,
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
        self.insert(
            Rgba {
                width: 1,
                height: 1,
                bytes: vec![255; 4],
            },
            true,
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
            let decoded = Rgba {
                width: *width,
                height: *height,
                bytes: bytes[..(*width as usize * *height as usize * 4)].to_vec(),
            };
            let handle = self.insert(decoded, srgb)?;
            self.image_handles.insert(key, handle);
            return Ok(handle);
        }
        let (mime, view) = match image.source() {
            gltf::image::Source::View { view, mime_type } => (mime_type, view),
            gltf::image::Source::Uri { .. } => return Err(GltfError::unsupported("URI images")),
        };
        let bytes = &self.blob[view.offset()..view.offset() + view.length()];
        let rgba = match mime {
            "image/png" => decode_png(bytes),
            "image/jpeg" => decode_jpeg(bytes),
            "image/ktx2" => return Err(GltfError::unsupported("KTX2 images")),
            mime => return Err(GltfError::Unsupported(format!("image type {mime}"))),
        }
        .map_err(|reason| GltfError::Image {
            index: image.index(),
            reason,
        })?;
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
            bytes.reserve(nw * nh * 4);
            for y in 0..nh {
                for x in 0..nw {
                    let xs = x * w / nw..(x + 1) * w / nw;
                    let ys = y * h / nh..(y + 1) * h / nh;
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

fn average(
    bytes: &[u8],
    width: usize,
    xs: std::ops::Range<usize>,
    ys: std::ops::Range<usize>,
    linear: Option<&[f32; 256]>,
) -> [u8; 4] {
    let count =
        f32::from(u8::try_from(xs.len() * ys.len()).expect("mip footprint is at most 3 by 3"));
    let mut sums = [0.0; 4];
    for y in ys {
        for x in xs.clone() {
            let offset = 4 * (y * width + x);
            for (c, sum) in sums.iter_mut().enumerate() {
                let v = bytes[offset + c];
                *sum += if let Some(table) = linear.filter(|_| c < 3) {
                    table[v as usize]
                } else {
                    f32::from(v) / 255.0
                };
            }
        }
    }
    std::array::from_fn(|c| {
        let value = sums[c] / count;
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

fn check_size(width: u32, height: u32) -> Result<(), String> {
    if width == 0 || height == 0 || u64::from(width) * u64::from(height) > (DECODE_LIMIT / 4) as u64
    {
        return Err("RGBA image exceeds decode limit or is empty".to_owned());
    }
    Ok(())
}

fn decode_png(bytes: &[u8]) -> Result<Rgba, String> {
    let mut decoder = png::Decoder::new(Cursor::new(bytes));
    decoder.set_transformations(png::Transformations::normalize_to_color8());
    decoder.set_limits(png::Limits {
        bytes: DECODE_LIMIT,
    });
    let mut reader = decoder.read_info().map_err(|e| e.to_string())?;
    check_size(reader.info().width, reader.info().height)?;
    let size = reader
        .output_buffer_size()
        .ok_or("PNG output size overflow")?;
    let mut output = vec![0; size];
    let frame = reader.next_frame(&mut output).map_err(|e| e.to_string())?;
    let pixels = &output[..frame.buffer_size()];
    let bytes = match frame.color_type {
        png::ColorType::Grayscale => pixels.iter().flat_map(|&v| [v, v, v, 255]).collect(),
        png::ColorType::GrayscaleAlpha => pixels
            .chunks_exact(2)
            .flat_map(|p| [p[0], p[0], p[0], p[1]])
            .collect(),
        png::ColorType::Rgb => pixels
            .chunks_exact(3)
            .flat_map(|p| [p[0], p[1], p[2], 255])
            .collect(),
        png::ColorType::Rgba => {
            output.truncate(frame.buffer_size());
            output
        }
        png::ColorType::Indexed => return Err("PNG decoder did not expand the palette".to_owned()),
    };
    Ok(Rgba {
        width: frame.width,
        height: frame.height,
        bytes,
    })
}

fn decode_jpeg(bytes: &[u8]) -> Result<Rgba, String> {
    use jpeg_decoder::PixelFormat;
    let mut decoder = jpeg_decoder::Decoder::new(bytes);
    decoder.set_max_decoding_buffer_size(DECODE_LIMIT);
    decoder.read_info().map_err(|e| e.to_string())?;
    let info = decoder.info().ok_or("missing JPEG header")?;
    let [width, height] = [u32::from(info.width), u32::from(info.height)];
    check_size(width, height)?;
    let pixels = decoder.decode().map_err(|e| e.to_string())?;
    let bytes = match info.pixel_format {
        PixelFormat::L8 => pixels.into_iter().flat_map(|v| [v, v, v, 255]).collect(),
        PixelFormat::RGB24 => pixels
            .chunks_exact(3)
            .flat_map(|p| [p[0], p[1], p[2], 255])
            .collect(),
        _ => return Err("glTF JPEG must be 8-bit RGB or grayscale".to_owned()),
    };
    Ok(Rgba {
        width,
        height,
        bytes,
    })
}
