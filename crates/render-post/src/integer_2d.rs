//! Integer 2D compute passes: sprite stamping into a word buffer and layer
//! composition into an `rgba8unorm` storage texture. Both use only 8-bit
//! channels and integer arithmetic: no sRGB conversion, hardware blending,
//! filtering or scaling. Pixel words are 32 bits with red in the highest
//! byte, then green, blue, and a low byte, and source rows are stored top
//! row first.

use wgpu::util::DeviceExt;

/// Maximum sprites in one [`stamp_sprites`] call.
pub const MAX_SPRITES: usize = 1_024;
/// Maximum destination-pixel and sprite combinations in one [`stamp_sprites`]
/// call: the sum of each sprite's area, counted before clipping.
pub const MAX_SPRITE_WORK: u64 = 16_777_216;
/// Maximum layers in one [`compose_layers`] call.
pub const MAX_LAYERS: usize = 8_192;
/// Maximum source words spanned by the images of one [`compose_layers`] call.
pub const MAX_SOURCE_WORDS: u64 = 1_048_576;
/// Words in one sprite record of the uniform block the stamp shader reads.
const SPRITE_RECORD_WORDS: usize = 13;
/// Words in one layer record of the uniform block the composite shader reads.
const LAYER_RECORD_WORDS: usize = 10;
const WORKGROUP_X: u32 = 16;
const WORKGROUP_Y: u32 = 16;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SpriteMode {
    /// The source word is written unchanged, all 32 bits.
    Opaque,
    /// A source word equal to the key in all 32 bits is skipped; any other
    /// word is written with its low byte set to zero.
    ColourKey,
    /// The low byte of the source word indexes a 256-word palette in the
    /// source buffer. An optional key index is skipped, tested before the
    /// palette lookup. Otherwise the palette word is written with its low
    /// byte set to zero.
    Palette,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Sprite {
    pub first: u32,
    pub stride: u32,
    pub size: [u32; 2],
    pub origin: [i32; 2],
    pub clip: [i32; 4],
    pub mode: SpriteMode,
    pub key: Option<u32>,
    pub palette: Option<u32>,
}

impl Sprite {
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
            key: None,
            palette: None,
        }
    }

    pub fn colour_key(
        first: u32,
        stride: u32,
        size: [u32; 2],
        origin: [i32; 2],
        clip: [i32; 4],
        key: u32,
    ) -> Self {
        Self {
            key: Some(key),
            ..Self::opaque(first, stride, size, origin, clip)
        }
    }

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
            mode: SpriteMode::Palette,
            key: key.map(u32::from),
            palette: Some(palette),
            ..Self::opaque(first, stride, size, origin, clip)
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Layer {
    Image {
        first: u32,
        size: [u32; 2],
        clip: [i32; 4],
        low_byte_is_alpha: bool,
        opacity: u8,
    },
    Colour {
        rgb: [u8; 3],
        opacity: u8,
    },
}

#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum Integer2dError {
    #[error("sprite {index}: source and destination are the same buffer")]
    SameBuffer { index: usize },
    #[error("source buffer lacks storage usage")]
    SourceUsage,
    #[error("destination buffer lacks storage usage")]
    DestinationUsage,
    #[error("destination extent {extent:?} is empty")]
    EmptyExtent { extent: [u32; 2] },
    #[error("destination extent {extent:?} exceeds the device limit {limit}")]
    ExtentLimit { extent: [u32; 2], limit: u32 },
    #[error("destination pixel count exceeds the buffer size {size} words")]
    DestinationSize { size: u64 },
    #[error("sprite {index}: source rectangle is empty")]
    EmptySprite { index: usize },
    #[error("sprite {index}: stride {stride} is smaller than width {width}")]
    Stride {
        index: usize,
        stride: u32,
        width: u32,
    },
    #[error("sprite {index}: source rectangle ends outside the source buffer")]
    SourceOutside { index: usize },
    #[error("sprite {index}: palette is outside the source buffer")]
    PaletteOutside { index: usize },
    #[error("sprite {index}: clip rectangle is inverted")]
    InvertedClip { index: usize },
    #[error("sprite {index}: colour key mode needs a key")]
    MissingKey { index: usize },
    #[error("sprite {index}: palette mode needs a palette")]
    MissingPalette { index: usize },
    #[error("sprite {index}: key index {key} exceeds 255")]
    KeyIndex { index: usize, key: u32 },
    #[error("sprite {index}: opaque mode takes no key or palette")]
    UnusedSpriteKey { index: usize },
    #[error("sprite {index}: colour key mode takes no palette")]
    UnusedSpritePalette { index: usize },
    #[error("more than {limit} sprites in one pass")]
    TooManySprites { limit: usize },
    #[error("sprite work exceeds {limit} destination-pixel and sprite combinations")]
    TooMuchWork { limit: u64 },
    #[error("layer {index}: image is empty")]
    EmptyImage { index: usize },
    #[error("layer {index}: image is outside the pixel buffer")]
    ImageOutside { index: usize },
    #[error("layer {index}: clip rectangle is inverted")]
    LayerClip { index: usize },
    #[error("more than {limit} layers in one pass")]
    TooManyLayers { limit: usize },
    #[error("layer source words exceed {limit}")]
    TooManySourceWords { limit: u64 },
    #[error("pixel buffer lacks storage usage")]
    PixelUsage,
    #[error("destination texture is not {width}x{height} rgba8unorm storage")]
    DestinationTexture { width: u32, height: u32 },
}

fn sprite_record(sprite: &Sprite) -> [u32; SPRITE_RECORD_WORDS] {
    let key = match sprite.mode {
        SpriteMode::Palette => sprite.key.unwrap_or(256),
        _ => sprite.key.unwrap_or(0),
    };
    let mode = match sprite.mode {
        SpriteMode::Opaque => 0,
        SpriteMode::ColourKey => 1,
        SpriteMode::Palette => 2,
    };
    [
        sprite.first,
        sprite.stride,
        sprite.size[0],
        sprite.size[1],
        sprite.origin[0] as u32,
        sprite.origin[1] as u32,
        sprite.clip[0] as u32,
        sprite.clip[1] as u32,
        sprite.clip[2] as u32,
        sprite.clip[3] as u32,
        mode,
        key,
        sprite.palette.unwrap_or(0),
    ]
}

fn layer_record(layer: &Layer) -> [u32; LAYER_RECORD_WORDS] {
    match *layer {
        Layer::Image {
            first,
            size,
            clip,
            low_byte_is_alpha,
            opacity,
        } => [
            0,
            first,
            size[0],
            size[1],
            clip[0] as u32,
            clip[1] as u32,
            clip[2] as u32,
            clip[3] as u32,
            u32::from(low_byte_is_alpha),
            u32::from(opacity),
        ],
        Layer::Colour { rgb, opacity } => [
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
        ],
    }
}

/// Records one workgroup dispatch that walks the sprite list in order, so
/// the last sprite that writes a pixel wins and a skipped pixel keeps its
/// previous contents. The uniform block holds every sprite record, so the
/// dispatch is bounded by [`MAX_SPRITES`] and [`MAX_SPRITE_WORK`].
fn record_stamp(
    device: &wgpu::Device,
    encoder: &mut wgpu::CommandEncoder,
    source: &wgpu::Buffer,
    destination: &wgpu::Buffer,
    extent: [u32; 2],
    sprites: &[Sprite],
) -> Result<(), Integer2dError> {
    let mut params = Vec::with_capacity(4 + sprites.len() * SPRITE_RECORD_WORDS);
    params.extend_from_slice(&[
        extent[0],
        extent[1],
        u32::try_from(sprites.len()).unwrap(),
        0,
    ]);
    for sprite in sprites {
        params.extend_from_slice(&sprite_record(sprite));
    }
    let mut bytes = Vec::with_capacity(params.len() * 4);
    for word in params {
        bytes.extend_from_slice(&word.to_le_bytes());
    }
    let uniform = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
        label: Some("integer 2d sprite params"),
        contents: &bytes,
        usage: wgpu::BufferUsages::UNIFORM,
    });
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
    let group = device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("integer 2d sprite stamp"),
        layout: &pipeline.get_bind_group_layout(0),
        entries: &[
            wgpu::BindGroupEntry {
                binding: 0,
                resource: source.as_entire_binding(),
            },
            wgpu::BindGroupEntry {
                binding: 1,
                resource: destination.as_entire_binding(),
            },
            wgpu::BindGroupEntry {
                binding: 2,
                resource: uniform.as_entire_binding(),
            },
        ],
    });
    let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
        label: Some("integer 2d sprite stamp"),
        timestamp_writes: None,
    });
    pass.set_pipeline(&pipeline);
    pass.set_bind_group(0, &group, &[]);
    pass.dispatch_work_groups(1, 1, 1);
    Ok(())
}

/// Draws `sprites` in list order from `source` into the tightly packed
/// destination buffer of the given extent, recording into `encoder` and
/// never submitting. An empty list, or a list that draws nothing, records
/// no GPU work. The destination pixel count is limited by the buffer size
/// and by `device.limits().max_texture_dimension_2d`; the number of sprites
/// and the total pre-clip pixel work are limited by [`MAX_SPRITES`] and
/// [`MAX_SPRITE_WORK`]. Source and destination buffers must carry
/// `BufferUsages::STORAGE`; source and destination must be different
/// buffers. A zero-width or zero-height sprite, a stride smaller than its
/// width, a source rectangle or palette outside the source buffer, or an
/// inverted clip is rejected before any work is recorded, even when
/// clipping would hide the offending part. A sprite wholly outside the
/// destination draws nothing and is not an error.
///
/// # Errors
/// Returns an [`Integer2dError`] naming the sprite index where one applies.
pub fn stamp_sprites(
    device: &wgpu::Device,
    encoder: &mut wgpu::CommandEncoder,
    source: &wgpu::Buffer,
    destination: &wgpu::Buffer,
    extent: [u32; 2],
    sprites: &[Sprite],
) -> Result<(), Integer2dError> {
    if std::ptr::eq(source, destination) {
        return Err(Integer2dError::SameBuffer { index: 0 });
    }
    if !source.usage().contains(wgpu::BufferUsages::STORAGE) {
        return Err(Integer2dError::SourceUsage);
    }
    if !destination.usage().contains(wgpu::BufferUsages::STORAGE) {
        return Err(Integer2dError::DestinationUsage);
    }
    if extent[0] == 0 || extent[1] == 0 {
        return Err(Integer2dError::EmptyExtent { extent });
    }
    let limit = device.limits().max_texture_dimension_2d;
    if extent[0] > limit || extent[1] > limit {
        return Err(Integer2dError::ExtentLimit { extent, limit });
    }
    let pixels = u64::from(extent[0])
        .checked_mul(u64::from(extent[1]))
        .ok_or(Integer2dError::DestinationSize {
            size: destination.size(),
        })?;
    if pixels * 4 > destination.size() {
        return Err(Integer2dError::DestinationSize {
            size: destination.size(),
        });
    }
    if sprites.len() > MAX_SPRITES {
        return Err(Integer2dError::TooManySprites { limit: MAX_SPRITES });
    }
    let mut work: u64 = 0;
    for sprite in sprites {
        work = work.saturating_add(u64::from(sprite.size[0]) * u64::from(sprite.size[1]));
        if work > MAX_SPRITE_WORK {
            return Err(Integer2dError::TooMuchWork {
                limit: MAX_SPRITE_WORK,
            });
        }
    }
    let source_words = source.size() / 4;
    for (index, sprite) in sprites.iter().enumerate() {
        validate_sprite(index, sprite, source_words)?;
    }
    if sprites.is_empty() {
        return Ok(());
    }
    record_stamp(device, encoder, source, destination, extent, sprites)
}

fn validate_sprite(index: usize, sprite: &Sprite, source_words: u64) -> Result<(), Integer2dError> {
    if sprite.size[0] == 0 || sprite.size[1] == 0 {
        return Err(Integer2dError::EmptySprite { index });
    }
    if sprite.stride < sprite.size[0] {
        return Err(Integer2dError::Stride {
            index,
            stride: sprite.stride,
            width: sprite.size[0],
        });
    }
    if sprite.clip[0] > sprite.clip[2] || sprite.clip[1] > sprite.clip[3] {
        return Err(Integer2dError::InvertedClip { index });
    }
    match sprite.mode {
        SpriteMode::Opaque => {
            if sprite.key.is_some() || sprite.palette.is_some() {
                return Err(Integer2dError::UnusedSpriteKey { index });
            }
        }
        SpriteMode::ColourKey => {
            if sprite.key.is_none() {
                return Err(Integer2dError::MissingKey { index });
            }
            if sprite.palette.is_some() {
                return Err(Integer2dError::UnusedSpritePalette { index });
            }
        }
        SpriteMode::Palette => {
            if sprite.palette.is_none() {
                return Err(Integer2dError::MissingPalette { index });
            }
            if let Some(key) = sprite.key {
                if key > 255 {
                    return Err(Integer2dError::KeyIndex { index, key });
                }
            }
        }
    }
    let last = u64::from(sprite.first)
        .checked_add((u64::from(sprite.size[1]) - 1) * u64::from(sprite.stride))
        .and_then(|base| base.checked_add(u64::from(sprite.size[0]) - 1));
    if last.is_none_or(|end| end >= source_words) {
        return Err(Integer2dError::SourceOutside { index });
    }
    if sprite.mode == SpriteMode::Palette {
        let palette = sprite.palette.unwrap();
        if u64::from(palette) + 255 >= source_words {
            return Err(Integer2dError::PaletteOutside { index });
        }
    }
    Ok(())
}

/// Records one compute pass over `destination` that composites every layer,
/// in order, into an `rgba8unorm` storage texture of `extent`, starting from
/// opaque black. The output texture must be exactly `extent` and carry
/// `STORAGE_BINDING | COPY_SRC` usage. The pixel buffer must carry
/// `BufferUsages::STORAGE`.
///
/// # Errors
/// Returns an [`Integer2dError`] naming the layer index where one applies.
pub fn compose_layers(
    device: &wgpu::Device,
    encoder: &mut wgpu::CommandEncoder,
    pixels: &wgpu::Buffer,
    destination: &wgpu::Texture,
    extent: [u32; 2],
    layers: &[Layer],
    flip: bool,
) -> Result<(), Integer2dError> {
    if extent[0] == 0 || extent[1] == 0 {
        return Err(Integer2dError::EmptyExtent { extent });
    }
    let limit = device.limits().max_texture_dimension_2d;
    if extent[0] > limit || extent[1] > limit {
        return Err(Integer2dError::ExtentLimit { extent, limit });
    }
    if destination.width() != extent[0]
        || destination.height() != extent[1]
        || destination.format() != wgpu::TextureFormat::Rgba8Unorm
        || !destination
            .usage()
            .contains(wgpu::TextureUsages::STORAGE_BINDING)
        || !destination.usage().contains(wgpu::TextureUsages::COPY_SRC)
    {
        return Err(Integer2dError::DestinationTexture {
            width: extent[0],
            height: extent[1],
        });
    }
    if !pixels.usage().contains(wgpu::BufferUsages::STORAGE) {
        return Err(Integer2dError::PixelUsage);
    }
    if layers.len() > MAX_LAYERS {
        return Err(Integer2dError::TooManyLayers { limit: MAX_LAYERS });
    }
    let pixel_words = pixels.size() / 4;
    let mut source_words: u64 = 0;
    for (index, layer) in layers.iter().enumerate() {
        if let Layer::Image {
            first, size, clip, ..
        } = layer
        {
            if size[0] == 0 || size[1] == 0 {
                return Err(Integer2dError::EmptyImage { index });
            }
            if clip[0] > clip[2] || clip[1] > clip[3] {
                return Err(Integer2dError::LayerClip { index });
            }
            let end = u64::from(*first)
                .checked_add(u64::from(size[0]) * u64::from(size[1]))
                .ok_or(Integer2dError::ImageOutside { index })?;
            if end > pixel_words {
                return Err(Integer2dError::ImageOutside { index });
            }
            source_words = source_words.saturating_add(u64::from(size[0]) * u64::from(size[1]));
            if source_words > MAX_SOURCE_WORDS {
                return Err(Integer2dError::TooManySourceWords {
                    limit: MAX_SOURCE_WORDS,
                });
            }
        }
    }
    let mut params = Vec::with_capacity(4 + layers.len() * LAYER_RECORD_WORDS);
    params.extend_from_slice(&[
        extent[0],
        extent[1],
        u32::try_from(layers.len()).unwrap(),
        u32::from(flip),
    ]);
    for layer in layers {
        params.extend_from_slice(&layer_record(layer));
    }
    let mut bytes = Vec::with_capacity(params.len() * 4);
    for word in params {
        bytes.extend_from_slice(&word.to_le_bytes());
    }
    let uniform = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
        label: Some("integer 2d layer params"),
        contents: &bytes,
        usage: wgpu::BufferUsages::UNIFORM,
    });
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
    let view = destination.create_view(&wgpu::TextureViewDescriptor::default());
    let group = device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("integer 2d layer composite"),
        layout: &pipeline.get_bind_group_layout(0),
        entries: &[
            wgpu::BindGroupEntry {
                binding: 0,
                resource: pixels.as_entire_binding(),
            },
            wgpu::BindGroupEntry {
                binding: 1,
                resource: wgpu::BindingResource::TextureView(&view),
            },
            wgpu::BindGroupEntry {
                binding: 2,
                resource: uniform.as_entire_binding(),
            },
        ],
    });
    let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
        label: Some("integer 2d layer composite"),
        timestamp_writes: None,
    });
    pass.set_pipeline(&pipeline);
    pass.set_bind_group(0, &group, &[]);
    pass.dispatch_work_groups(
        extent[0].div_ceil(WORKGROUP_X),
        extent[1].div_ceil(WORKGROUP_Y),
        1,
    );
    Ok(())
}
