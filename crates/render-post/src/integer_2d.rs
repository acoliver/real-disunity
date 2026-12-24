//! Integer 2D compute passes for sprite stamping and layer composition.
//! Pixel buffers contain top-row-first 32-bit words in red, green, blue, and
//! low-byte order. Sprite stamping accepts up to [`MAX_SPRITES`] sprites and
//! [`MAX_SPRITE_WORK`] visible destination-pixel/sprite combinations per call.
//! Layer composition accepts up to [`MAX_LAYERS`] layers. Images may share
//! source words; the storage binding limit is the only aggregate source limit.

use wgpu::util::DeviceExt;

/// Maximum number of sprites accepted by one stamping call.
pub const MAX_SPRITES: usize = 1_024;
/// Maximum sum of visible destination pixels across all sprites in one call.
pub const MAX_SPRITE_WORK: u64 = 16_777_216;
/// Maximum number of layers accepted by one composition call.
pub const MAX_LAYERS: usize = 8_192;
const SPRITE_WORDS: usize = 11;
const LAYER_WORDS: usize = 11;
const WORKGROUP: u32 = 16;

/// How a sprite's source words are transferred to the destination.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SpriteMode {
    /// Writes all 32 source bits.
    Opaque,
    /// Skips exact 32-bit matches; writes all other words with low byte zero.
    ColourKey(u32),
    /// Uses the low source byte as an index; `first` is a source-word offset.
    Palette { key: Option<u8>, first: u32 },
}

/// One sprite in a [`SpriteStampPass::stamp`] list. Later sprites draw over earlier ones.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Sprite {
    /// First source word.
    pub first: u32,
    /// Number of source words between row starts.
    pub stride: u32,
    /// Source width and height in pixels.
    pub size: [u32; 2],
    /// Signed destination-pixel coordinate of the sprite top-left.
    pub origin: [i32; 2],
    /// Signed half-open destination clip `[left, top, right, bottom]`.
    pub clip: [i32; 4],
    /// Transfer mode applied to each visible source pixel.
    pub mode: SpriteMode,
}
impl Sprite {
    /// Creates an opaque sprite. Source offsets/stride are words; size, origin, and clip are pixels.
    pub fn opaque(
        first: u32,
        stride: u32,
        size: [u32; 2],
        origin: [i32; 2],
        clip: [i32; 4],
    ) -> Self {
        Self {
            first,
            stride,
            size,
            origin,
            clip,
            mode: SpriteMode::Opaque,
        }
    }
    /// Creates a colour-key sprite. The exact 32-bit `key` is skipped.
    pub fn colour_key(
        first: u32,
        stride: u32,
        size: [u32; 2],
        origin: [i32; 2],
        clip: [i32; 4],
        key: u32,
    ) -> Self {
        Self {
            first,
            stride,
            size,
            origin,
            clip,
            mode: SpriteMode::ColourKey(key),
        }
    }
    /// Creates a palette sprite using 256 words beginning at `palette`.
    pub fn palette(
        first: u32,
        stride: u32,
        size: [u32; 2],
        origin: [i32; 2],
        clip: [i32; 4],
        key: Option<u8>,
        palette: u32,
    ) -> Self {
        Self {
            first,
            stride,
            size,
            origin,
            clip,
            mode: SpriteMode::Palette {
                key,
                first: palette,
            },
        }
    }
}

/// Integer divisor used to blend a layer over the pixels below it.
///
/// The layer weight is `source alpha * opacity / 255`, truncated. Each output
/// channel is `(source * weight + below * (divisor - weight)) / divisor`,
/// truncated. Weight 0 keeps the pixels below and weight 255 copies the source
/// with either divisor.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BlendDivisor {
    /// Divide by 255, so weights are fractions of full opacity.
    By255,
    /// Divide by 256, so weights are eight-bit fixed-point fractions.
    By256,
}

/// One layer in a [`LayerCompositePass::compose`] list, ordered bottom to top.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Layer {
    /// Source image, clipped in destination coordinates.
    Image {
        /// First source word.
        first: u32,
        /// Width and height in pixels.
        size: [u32; 2],
        /// Signed half-open destination-pixel rectangle.
        clip: [i32; 4],
        /// Interpret the source low byte as alpha rather than forcing 255.
        low_byte_is_alpha: bool,
        /// Layer opacity in the inclusive range 0 through 255.
        opacity: u8,
        /// Divisor for blending this layer.
        divisor: BlendDivisor,
    },
    /// Solid colour covering the full destination.
    Colour {
        /// Red, green, and blue channel values.
        rgb: [u8; 3],
        /// Layer opacity in the inclusive range 0 through 255.
        opacity: u8,
        /// Divisor for blending this layer.
        divisor: BlendDivisor,
    },
}

/// Why a stamping or composition call was rejected.
#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum Integer2dError {
    #[error("source and destination are the same buffer")]
    /// Source and destination handles refer to the same buffer.
    SameBuffer,
    #[error("source buffer lacks storage usage")]
    /// The source buffer does not have storage usage.
    SourceUsage,
    #[error("destination buffer lacks storage usage")]
    /// The destination buffer does not have storage usage.
    DestinationUsage,
    #[error("pixel buffer lacks storage usage")]
    /// The layer pixel buffer does not have storage usage.
    PixelUsage,
    #[error("pixel buffer must contain at least one 32-bit word")]
    /// The layer pixel buffer is smaller than one word.
    EmptyPixelBuffer,
    #[error("buffer size {size} exceeds storage binding limit {limit}")]
    /// A buffer exceeds the device storage binding size.
    BindingLimit { size: u64, limit: u64 },
    #[error("destination extent {extent:?} is empty")]
    /// The destination width or height is zero.
    EmptyExtent { extent: [u32; 2] },
    #[error("destination extent {extent:?} exceeds texture limit {limit}")]
    /// A destination extent exceeds the device texture dimension limit.
    ExtentLimit { extent: [u32; 2], limit: u32 },
    #[error(
        "destination extent {extent:?} requires {groups} compute workgroups per dimension, limit is {limit}"
    )]
    /// The destination extent exceeds the compute dispatch workgroup limit.
    DispatchLimit {
        extent: [u32; 2],
        groups: u32,
        limit: u32,
    },
    #[error("destination pixel count exceeds destination buffer size {size} bytes")]
    /// The destination pixel area does not fit in its buffer.
    DestinationSize { size: u64 },
    #[error("sprite {index}: source rectangle is empty")]
    /// The sprite source width or height is zero.
    EmptySprite { index: usize },
    #[error("sprite {index}: stride {stride} is smaller than width {width}")]
    /// The sprite row stride is smaller than its source width.
    Stride {
        index: usize,
        stride: u32,
        width: u32,
    },
    #[error("sprite {index}: source rectangle ends outside source buffer")]
    /// The complete sprite source rectangle is outside its buffer.
    SourceOutside { index: usize },
    #[error("sprite {index}: palette is outside source buffer")]
    /// The 256-word palette is outside the source buffer.
    PaletteOutside { index: usize },
    #[error("sprite {index}: clip rectangle is inverted")]
    /// A sprite clip has right before left or bottom before top.
    InvertedClip { index: usize },
    #[error("more than {limit} sprites in one pass")]
    /// The sprite count exceeds [`MAX_SPRITES`].
    TooManySprites { limit: usize },
    #[error("sprite work exceeds {limit} visible pixel combinations")]
    /// Visible sprite-pixel combinations exceed [`MAX_SPRITE_WORK`].
    TooMuchWork { limit: u64 },
    #[error("layer {index}: image is empty")]
    /// The image width or height is zero.
    EmptyImage { index: usize },
    #[error("layer {index}: image is outside pixel buffer")]
    /// The complete image source area is outside the pixel buffer.
    ImageOutside { index: usize },
    #[error("layer {index}: clip rectangle is inverted")]
    /// A layer clip has right before left or bottom before top.
    LayerClip { index: usize },
    #[error("more than {limit} layers in one pass")]
    /// The layer count exceeds [`MAX_LAYERS`].
    TooManyLayers { limit: usize },
    #[error("destination texture format is {actual:?}, expected rgba8unorm")]
    /// The output texture format is not `rgba8unorm`.
    DestinationFormat { actual: wgpu::TextureFormat },
    #[error("destination texture lacks storage-binding usage")]
    /// The output texture lacks storage binding usage.
    DestinationTextureUsage,
}

/// Compute pass that stamps an ordered sprite list into a pixel buffer.
pub struct SpriteStampPass {
    pipeline: wgpu::ComputePipeline,
}
impl SpriteStampPass {
    /// Builds the compute pipeline on `device`.
    pub fn new(device: &wgpu::Device) -> Self {
        let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("integer 2d sprite stamp"),
            source: wgpu::ShaderSource::Wgsl(include_str!("sprite_stamp.wgsl").into()),
        });
        let pipeline = device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
            label: Some("integer 2d sprite stamp"),
            layout: None,
            module: &module,
            entry_point: Some("main"),
            compilation_options: wgpu::PipelineCompilationOptions::default(),
            cache: None,
        });
        Self { pipeline }
    }

    /// Records into the caller's encoder without submitting. `extent` is the
    /// destination width and height in pixels, tightly packed from word zero.
    /// Buffers need storage usage and must fit the device storage-binding limit.
    /// At most [`MAX_SPRITES`] sprites and [`MAX_SPRITE_WORK`] visible
    /// pixel/sprite combinations are accepted. Empty or fully clipped input
    /// records no work. Origins and clips are signed destination-pixel
    /// coordinates; clipping does not shift source pixels. Rejections return
    /// [`Integer2dError`] before commands are recorded.
    pub fn stamp(
        &self,
        device: &wgpu::Device,
        encoder: &mut wgpu::CommandEncoder,
        source: &wgpu::Buffer,
        destination: &wgpu::Buffer,
        extent: [u32; 2],
        sprites: &[Sprite],
    ) -> Result<(), Integer2dError> {
        validate_buffers(device, source, destination, extent)?;
        if sprites.len() > MAX_SPRITES {
            return Err(Integer2dError::TooManySprites { limit: MAX_SPRITES });
        }
        let mut records = Vec::with_capacity(sprites.len() * SPRITE_WORDS);
        let mut work = 0u64;
        for (index, sprite) in sprites.iter().enumerate() {
            validate_sprite(index, sprite, source.size() / 4)?;
            let Some((x0, y0, x1, y1, sx, sy)) = visible(sprite, extent) else {
                continue;
            };
            work = work.saturating_add(u64::from(x1 - x0) * u64::from(y1 - y0));
            if work > MAX_SPRITE_WORK {
                return Err(Integer2dError::TooMuchWork {
                    limit: MAX_SPRITE_WORK,
                });
            }
            let (kind, key, palette) = match sprite.mode {
                SpriteMode::Opaque => (0, 0, 0),
                SpriteMode::ColourKey(k) => (1, k, 0),
                SpriteMode::Palette { key, first } => (2, key.map_or(256, u32::from), first),
            };
            records.extend_from_slice(&[
                sprite.first,
                sprite.stride,
                kind,
                key,
                palette,
                x0,
                y0,
                x1,
                y1,
                sx,
                sy,
            ]);
        }
        if records.is_empty() {
            return Ok(());
        }
        let params = storage_words(
            device,
            "integer 2d sprite records",
            &[
                extent[0],
                extent[1],
                u32::try_from(records.len() / SPRITE_WORDS).expect("sprite count fits u32"),
                0,
            ],
            &records,
        );
        let group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("integer 2d sprite stamp"),
            layout: &self.pipeline.get_bind_group_layout(0),
            entries: &[
                buffer_entry(0, source),
                buffer_entry(1, destination),
                buffer_entry(2, &params),
            ],
        });
        let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
            label: Some("integer 2d sprite stamp"),
            timestamp_writes: None,
        });
        pass.set_pipeline(&self.pipeline);
        pass.set_bind_group(0, &group, &[]);
        pass.dispatch_workgroups(
            extent[0].div_ceil(WORKGROUP),
            extent[1].div_ceil(WORKGROUP),
            1,
        );
        Ok(())
    }
}

fn validate_buffers(
    device: &wgpu::Device,
    source: &wgpu::Buffer,
    destination: &wgpu::Buffer,
    extent: [u32; 2],
) -> Result<(), Integer2dError> {
    if source == destination {
        return Err(Integer2dError::SameBuffer);
    }
    if !source.usage().contains(wgpu::BufferUsages::STORAGE) {
        return Err(Integer2dError::SourceUsage);
    }
    if !destination.usage().contains(wgpu::BufferUsages::STORAGE) {
        return Err(Integer2dError::DestinationUsage);
    }
    let limit = device.limits().max_storage_buffer_binding_size;
    for buffer in [source, destination] {
        if buffer.size() > limit {
            return Err(Integer2dError::BindingLimit {
                size: buffer.size(),
                limit,
            });
        }
    }
    if extent.contains(&0) {
        return Err(Integer2dError::EmptyExtent { extent });
    }
    let dispatch_limit = device.limits().max_compute_workgroups_per_dimension;
    let groups = extent[0]
        .div_ceil(WORKGROUP)
        .max(extent[1].div_ceil(WORKGROUP));
    if groups > dispatch_limit {
        return Err(Integer2dError::DispatchLimit {
            extent,
            groups,
            limit: dispatch_limit,
        });
    }
    let needed = u64::from(extent[0]) * u64::from(extent[1]) * 4;
    if needed > destination.size() {
        return Err(Integer2dError::DestinationSize {
            size: destination.size(),
        });
    }
    Ok(())
}

fn validate_sprite(index: usize, s: &Sprite, words: u64) -> Result<(), Integer2dError> {
    if s.size.contains(&0) {
        return Err(Integer2dError::EmptySprite { index });
    }
    if s.stride < s.size[0] {
        return Err(Integer2dError::Stride {
            index,
            stride: s.stride,
            width: s.size[0],
        });
    }
    if s.clip[0] > s.clip[2] || s.clip[1] > s.clip[3] {
        return Err(Integer2dError::InvertedClip { index });
    }
    let end = u64::from(s.first)
        + (u64::from(s.size[1]) - 1) * u64::from(s.stride)
        + u64::from(s.size[0]);
    if end > words {
        return Err(Integer2dError::SourceOutside { index });
    }
    if let SpriteMode::Palette { first, .. } = s.mode
        && u64::from(first) + 256 > words
    {
        return Err(Integer2dError::PaletteOutside { index });
    }
    Ok(())
}

fn visible(s: &Sprite, extent: [u32; 2]) -> Option<(u32, u32, u32, u32, u32, u32)> {
    let left = i64::from(s.origin[0]).max(i64::from(s.clip[0])).max(0);
    let top = i64::from(s.origin[1]).max(i64::from(s.clip[1])).max(0);
    let right = (i64::from(s.origin[0]) + i64::from(s.size[0]))
        .min(i64::from(s.clip[2]))
        .min(i64::from(extent[0]));
    let bottom = (i64::from(s.origin[1]) + i64::from(s.size[1]))
        .min(i64::from(s.clip[3]))
        .min(i64::from(extent[1]));
    if right <= left || bottom <= top {
        return None;
    }
    // Edges lie inside the extent and offsets inside the sprite, both u32.
    let word = |value: i64| u32::try_from(value).expect("visible bounds fit u32");
    Some((
        word(left),
        word(top),
        word(right),
        word(bottom),
        word(left - i64::from(s.origin[0])),
        word(top - i64::from(s.origin[1])),
    ))
}

/// Compute pass that composites ordered layers into an `rgba8unorm` texture.
pub struct LayerCompositePass {
    pipeline: wgpu::ComputePipeline,
}
impl LayerCompositePass {
    /// Builds the compute pipeline on `device`.
    pub fn new(device: &wgpu::Device) -> Self {
        let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("integer 2d layer composite"),
            source: wgpu::ShaderSource::Wgsl(include_str!("layer_composite.wgsl").into()),
        });
        let pipeline = device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
            label: Some("integer 2d layer composite"),
            layout: None,
            module: &module,
            entry_point: Some("main"),
            compilation_options: wgpu::PipelineCompilationOptions::default(),
            cache: None,
        });
        Self { pipeline }
    }

    /// Composites ordered layers from opaque black into `destination`, recording
    /// but not submitting GPU work. The destination dimensions define the pixel
    /// extent and must be nonzero and within texture and dispatch limits. Image
    /// offsets and sizes are in words and pixels respectively. Even a list with
    /// no images requires a pixel buffer of at least one word. At most
    /// [`MAX_LAYERS`] layers are accepted; images may share source words. The
    /// destination must be `rgba8unorm` with storage-binding usage. Rejections
    /// return [`Integer2dError`] before commands are recorded.
    pub fn compose(
        &self,
        device: &wgpu::Device,
        encoder: &mut wgpu::CommandEncoder,
        pixels: &wgpu::Buffer,
        destination: &wgpu::Texture,
        layers: &[Layer],
        flip: bool,
    ) -> Result<(), Integer2dError> {
        let extent = [destination.width(), destination.height()];
        if extent.contains(&0) {
            return Err(Integer2dError::EmptyExtent { extent });
        }
        let limit = device.limits().max_texture_dimension_2d;
        if extent[0] > limit || extent[1] > limit {
            return Err(Integer2dError::ExtentLimit { extent, limit });
        }
        if destination.format() != wgpu::TextureFormat::Rgba8Unorm {
            return Err(Integer2dError::DestinationFormat {
                actual: destination.format(),
            });
        }
        if !destination
            .usage()
            .contains(wgpu::TextureUsages::STORAGE_BINDING)
        {
            return Err(Integer2dError::DestinationTextureUsage);
        }
        let dispatch_limit = device.limits().max_compute_workgroups_per_dimension;
        let groups = extent[0]
            .div_ceil(WORKGROUP)
            .max(extent[1].div_ceil(WORKGROUP));
        if groups > dispatch_limit {
            return Err(Integer2dError::DispatchLimit {
                extent,
                groups,
                limit: dispatch_limit,
            });
        }
        if !pixels.usage().contains(wgpu::BufferUsages::STORAGE) {
            return Err(Integer2dError::PixelUsage);
        }
        if pixels.size() < 4 {
            return Err(Integer2dError::EmptyPixelBuffer);
        }
        let binding_limit = device.limits().max_storage_buffer_binding_size;
        if pixels.size() > binding_limit {
            return Err(Integer2dError::BindingLimit {
                size: pixels.size(),
                limit: binding_limit,
            });
        }
        validate_layers(layers, pixels.size() / 4)?;
        let mut records = Vec::with_capacity(layers.len() * LAYER_WORDS);
        for layer in layers {
            records.extend_from_slice(&layer_record(layer));
        }
        let header = [
            extent[0],
            extent[1],
            u32::try_from(layers.len()).expect("layer count fits u32"),
            u32::from(flip),
        ];
        let params = storage_words(device, "integer 2d layer records", &header, &records);
        let view = destination.create_view(&wgpu::TextureViewDescriptor::default());
        let group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("integer 2d layer composite"),
            layout: &self.pipeline.get_bind_group_layout(0),
            entries: &[
                buffer_entry(0, pixels),
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::TextureView(&view),
                },
                buffer_entry(2, &params),
            ],
        });
        let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
            label: Some("integer 2d layer composite"),
            timestamp_writes: None,
        });
        pass.set_pipeline(&self.pipeline);
        pass.set_bind_group(0, &group, &[]);
        pass.dispatch_workgroups(
            extent[0].div_ceil(WORKGROUP),
            extent[1].div_ceil(WORKGROUP),
            1,
        );
        Ok(())
    }
}

fn validate_layers(layers: &[Layer], words: u64) -> Result<(), Integer2dError> {
    if layers.len() > MAX_LAYERS {
        return Err(Integer2dError::TooManyLayers { limit: MAX_LAYERS });
    }
    for (index, layer) in layers.iter().enumerate() {
        if let Layer::Image {
            first, size, clip, ..
        } = layer
        {
            if size.contains(&0) {
                return Err(Integer2dError::EmptyImage { index });
            }
            if clip[0] > clip[2] || clip[1] > clip[3] {
                return Err(Integer2dError::LayerClip { index });
            }
            let end = u64::from(size[0])
                .checked_mul(u64::from(size[1]))
                .and_then(|count| u64::from(*first).checked_add(count));
            if end.is_none_or(|end| end > words) {
                return Err(Integer2dError::ImageOutside { index });
            }
        }
    }
    Ok(())
}

fn layer_record(layer: &Layer) -> [u32; LAYER_WORDS] {
    match *layer {
        Layer::Image {
            first,
            size,
            clip,
            low_byte_is_alpha,
            opacity,
            divisor,
        } => [
            0,
            first,
            size[0],
            size[1],
            clip[0].cast_unsigned(),
            clip[1].cast_unsigned(),
            clip[2].cast_unsigned(),
            clip[3].cast_unsigned(),
            u32::from(low_byte_is_alpha),
            u32::from(opacity),
            divisor_word(divisor),
        ],
        Layer::Colour {
            rgb,
            opacity,
            divisor,
        } => [
            1,
            (u32::from(rgb[0]) << 16) | (u32::from(rgb[1]) << 8) | u32::from(rgb[2]),
            0,
            0,
            0,
            0,
            0,
            0,
            0,
            u32::from(opacity),
            divisor_word(divisor),
        ],
    }
}
const fn divisor_word(divisor: BlendDivisor) -> u32 {
    match divisor {
        BlendDivisor::By255 => 255,
        BlendDivisor::By256 => 256,
    }
}
fn buffer_entry(binding: u32, buffer: &wgpu::Buffer) -> wgpu::BindGroupEntry<'_> {
    wgpu::BindGroupEntry {
        binding,
        resource: buffer.as_entire_binding(),
    }
}
fn storage_words(
    device: &wgpu::Device,
    label: &str,
    header: &[u32],
    records: &[u32],
) -> wgpu::Buffer {
    let mut bytes = Vec::with_capacity((header.len() + records.len()) * 4);
    for word in header.iter().chain(records) {
        bytes.extend_from_slice(&word.to_le_bytes());
    }
    device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
        label: Some(label),
        contents: &bytes,
        usage: wgpu::BufferUsages::STORAGE,
    })
}

#[cfg(test)]
mod tests;
