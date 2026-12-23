//! Owned CPU byte surfaces in indexed and 32-bit pixel formats.
//!
//! A [`Surface`] owns its pixel storage, rows top to bottom, with a
//! stride counted in pixels. 32-bit pixels are `u32` words in
//! `0xRRGGBBAA` order: red in the high byte, the alpha or padding byte
//! low. `Rgbx8` keeps its low byte as padding, stored and returned
//! unchanged by word access; colour reads from `Rgbx8` report alpha
//! 255.

use thiserror::Error;

/// Pixel storage layout of a [`Surface`].
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum SurfaceFormat {
    /// 8-bit palette indexes into a 256-entry [`Palette`].
    Indexed8,
    /// 32-bit `0xRRGGBBXX` words; the low byte is padding.
    Rgbx8,
    /// 32-bit `0xRRGGBBAA` words.
    Rgba8,
}

impl SurfaceFormat {
    /// Whether pixels are palette indexes rather than 32-bit words.
    pub const fn is_indexed(self) -> bool {
        matches!(self, Self::Indexed8)
    }

    /// Whether the low byte of a 32-bit word carries alpha.
    pub const fn has_alpha(self) -> bool {
        matches!(self, Self::Rgba8)
    }
}

/// A colour with one byte per channel.
///
/// [`Rgba::to_word`] packs the channels as `0xRRGGBBAA`, red in the
/// high byte and alpha in the low byte.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct Rgba {
    /// Red channel.
    pub r: u8,
    /// Green channel.
    pub g: u8,
    /// Blue channel.
    pub b: u8,
    /// Alpha channel.
    pub a: u8,
}

impl Rgba {
    /// Opaque white.
    pub const WHITE: Self = Self {
        r: 255,
        g: 255,
        b: 255,
        a: 255,
    };

    /// Builds a colour from its four channel bytes.
    pub const fn new(r: u8, g: u8, b: u8, a: u8) -> Self {
        Self { r, g, b, a }
    }

    /// Packs the channels into a `0xRRGGBBAA` word.
    pub const fn to_word(self) -> u32 {
        u32::from_be_bytes([self.r, self.g, self.b, self.a])
    }

    /// Unpacks a `0xRRGGBBAA` word into its channels.
    pub const fn from_word(word: u32) -> Self {
        let bytes = word.to_be_bytes();
        Self {
            r: bytes[0],
            g: bytes[1],
            b: bytes[2],
            a: bytes[3],
        }
    }
}

/// Exactly 256 colour entries, indexed by `u8` palette indexes.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Palette {
    entries: [Rgba; 256],
}

impl Default for Palette {
    fn default() -> Self {
        Self::new()
    }
}

impl Palette {
    /// A palette of 256 opaque-white entries.
    pub const fn new() -> Self {
        Self {
            entries: [Rgba::WHITE; 256],
        }
    }

    /// All 256 entries, in index order.
    pub const fn entries(&self) -> &[Rgba; 256] {
        &self.entries
    }

    /// The entry at `index`.
    pub fn get(&self, index: u8) -> Rgba {
        self.entries[usize::from(index)]
    }

    /// Replaces the `colors.len()` entries starting at `first`.
    ///
    /// # Errors
    ///
    /// Returns [`SurfaceError::PaletteRange`] when the range passes
    /// entry 255, without changing the palette.
    pub fn set_range(&mut self, first: usize, colors: &[Rgba]) -> Result<(), SurfaceError> {
        if first >= 256 || colors.len() > 256 - first {
            return Err(SurfaceError::PaletteRange {
                first,
                len: colors.len(),
            });
        }
        self.entries[first..first + colors.len()].copy_from_slice(colors);
        Ok(())
    }
}

/// A transparent key: an index for [`SurfaceFormat::Indexed8`], a word
/// for the 32-bit formats. Key `0` is a valid key and differs from no
/// key.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum TransparentKey {
    /// Palette index, for [`SurfaceFormat::Indexed8`].
    Index(u8),
    /// Full 32-bit word, for [`SurfaceFormat::Rgbx8`] and
    /// [`SurfaceFormat::Rgba8`].
    Word(u32),
}

/// Row order for [`Surface::to_rgba8`].
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum RowOrder {
    /// The first stored row comes first.
    TopFirst,
    /// The last stored row comes first.
    BottomFirst,
}

/// Failure of a [`Surface`] or [`Palette`] operation.
#[derive(Debug, Error, Eq, PartialEq)]
pub enum SurfaceError {
    /// Size arithmetic overflowed.
    #[error("surface size arithmetic overflowed")]
    SizeOverflow,
    /// The stride is smaller than the width.
    #[error("stride {stride} is smaller than width {width}")]
    StrideTooSmall { stride: usize, width: usize },
    /// Pixel storage has the wrong length.
    #[error("surface storage expected {expected} pixels but contains {actual}")]
    LengthMismatch { expected: usize, actual: usize },
    /// A coordinate lies outside the surface.
    #[error("coordinate ({x}, {y}) is outside a {width}x{height} surface")]
    OutOfBounds {
        x: usize,
        y: usize,
        width: usize,
        height: usize,
    },
    /// A palette range passes entry 255.
    #[error("palette range starting at {first} with {len} entries passes entry 255")]
    PaletteRange { first: usize, len: usize },
    /// The surface format does not support the requested access.
    #[error("surface format {actual:?} does not provide {expected} access")]
    WrongFormat {
        expected: &'static str,
        actual: SurfaceFormat,
    },
    /// A transparent key of the wrong kind was set.
    #[error("transparent key {key:?} does not match surface format {format:?}")]
    WrongKeyKind {
        format: SurfaceFormat,
        key: TransparentKey,
    },
}

#[derive(Clone, Debug, Eq, PartialEq)]
enum Storage {
    Indexed {
        data: Vec<u8>,
        palette: Box<Palette>,
    },
    Words(Vec<u32>),
}

/// An owned pixel buffer with width, height and a pixel-counted
/// stride, rows top to bottom. `Indexed8` surfaces store `u8` indexes
/// and a [`Palette`]; the 32-bit formats store `u32` words.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Surface {
    format: SurfaceFormat,
    width: usize,
    height: usize,
    stride: usize,
    storage: Storage,
    transparent_key: Option<TransparentKey>,
}

impl Surface {
    /// A zero-filled surface with a tight stride equal to the width.
    /// An `Indexed8` surface starts with an all-white palette.
    ///
    /// # Errors
    ///
    /// Returns [`SurfaceError::SizeOverflow`] when the storage size
    /// cannot be computed.
    pub fn new(format: SurfaceFormat, width: usize, height: usize) -> Result<Self, SurfaceError> {
        Self::with_stride(format, width, height, width)
    }

    /// A zero-filled surface with an explicit stride, in pixels.
    /// An `Indexed8` surface starts with an all-white palette.
    ///
    /// # Errors
    ///
    /// Returns [`SurfaceError::StrideTooSmall`] when `stride` is
    /// smaller than `width`, and [`SurfaceError::SizeOverflow`] when
    /// the storage size cannot be computed.
    pub fn with_stride(
        format: SurfaceFormat,
        width: usize,
        height: usize,
        stride: usize,
    ) -> Result<Self, SurfaceError> {
        check_stride(width, stride)?;
        let len = storage_len(stride, height)?;
        let storage = match format {
            SurfaceFormat::Indexed8 => Storage::Indexed {
                data: vec![0; len],
                palette: Box::new(Palette::new()),
            },
            SurfaceFormat::Rgbx8 | SurfaceFormat::Rgba8 => Storage::Words(vec![0; len]),
        };
        Ok(Self {
            format,
            width,
            height,
            stride,
            storage,
            transparent_key: None,
        })
    }

    /// A 32-bit surface from existing words. `pixels` must hold
    /// `stride * height` words, padding included, in row order.
    ///
    /// # Errors
    ///
    /// Returns [`SurfaceError::WrongFormat`] for
    /// [`SurfaceFormat::Indexed8`], [`SurfaceError::StrideTooSmall`]
    /// when `stride` is smaller than `width`,
    /// [`SurfaceError::LengthMismatch`] when `pixels` has the wrong
    /// length, and [`SurfaceError::SizeOverflow`] when the storage
    /// size cannot be computed.
    pub fn from_words(
        format: SurfaceFormat,
        width: usize,
        height: usize,
        stride: usize,
        pixels: Vec<u32>,
    ) -> Result<Self, SurfaceError> {
        if format.is_indexed() {
            return Err(SurfaceError::WrongFormat {
                expected: "32-bit word storage",
                actual: format,
            });
        }
        check_stride(width, stride)?;
        let expected = storage_len(stride, height)?;
        if pixels.len() != expected {
            return Err(SurfaceError::LengthMismatch {
                expected,
                actual: pixels.len(),
            });
        }
        Ok(Self {
            format,
            width,
            height,
            stride,
            storage: Storage::Words(pixels),
            transparent_key: None,
        })
    }

    /// An indexed surface from existing palette indexes and a
    /// palette. `pixels` must hold `stride * height` indexes, padding
    /// included, in row order.
    ///
    /// # Errors
    ///
    /// Returns [`SurfaceError::StrideTooSmall`] when `stride` is
    /// smaller than `width`, [`SurfaceError::LengthMismatch`] when
    /// `pixels` has the wrong length, and
    /// [`SurfaceError::SizeOverflow`] when the storage size cannot be
    /// computed.
    pub fn from_indexes(
        width: usize,
        height: usize,
        stride: usize,
        pixels: Vec<u8>,
        palette: Palette,
    ) -> Result<Self, SurfaceError> {
        check_stride(width, stride)?;
        let expected = storage_len(stride, height)?;
        if pixels.len() != expected {
            return Err(SurfaceError::LengthMismatch {
                expected,
                actual: pixels.len(),
            });
        }
        Ok(Self {
            format: SurfaceFormat::Indexed8,
            width,
            height,
            stride,
            storage: Storage::Indexed {
                data: pixels,
                palette: Box::new(palette),
            },
            transparent_key: None,
        })
    }

    /// The pixel format.
    pub const fn format(&self) -> SurfaceFormat {
        self.format
    }

    /// The width in pixels.
    pub const fn width(&self) -> usize {
        self.width
    }

    /// The height in pixels.
    pub const fn height(&self) -> usize {
        self.height
    }

    /// The distance between row starts, in pixels. At least the width.
    pub const fn stride(&self) -> usize {
        self.stride
    }

    /// The whole index storage, `stride * height` bytes including row
    /// padding.
    ///
    /// # Errors
    ///
    /// Returns [`SurfaceError::WrongFormat`] for 32-bit formats.
    pub fn indexes(&self) -> Result<&[u8], SurfaceError> {
        match &self.storage {
            Storage::Indexed { data, .. } => Ok(data),
            Storage::Words(_) => Err(wrong_format(self.format, "Indexed8")),
        }
    }

    /// The whole index storage, mutable.
    ///
    /// # Errors
    ///
    /// Returns [`SurfaceError::WrongFormat`] for 32-bit formats.
    pub fn indexes_mut(&mut self) -> Result<&mut [u8], SurfaceError> {
        match &mut self.storage {
            Storage::Indexed { data, .. } => Ok(data),
            Storage::Words(_) => Err(wrong_format(self.format, "Indexed8")),
        }
    }

    /// The whole word storage, `stride * height` words including row
    /// padding.
    ///
    /// # Errors
    ///
    /// Returns [`SurfaceError::WrongFormat`] for
    /// [`SurfaceFormat::Indexed8`].
    pub fn words(&self) -> Result<&[u32], SurfaceError> {
        match &self.storage {
            Storage::Words(data) => Ok(data),
            Storage::Indexed { .. } => Err(wrong_format(self.format, "32-bit word storage")),
        }
    }

    /// The whole word storage, mutable.
    ///
    /// # Errors
    ///
    /// Returns [`SurfaceError::WrongFormat`] for
    /// [`SurfaceFormat::Indexed8`].
    pub fn words_mut(&mut self) -> Result<&mut [u32], SurfaceError> {
        match &mut self.storage {
            Storage::Words(data) => Ok(data),
            Storage::Indexed { .. } => Err(wrong_format(self.format, "32-bit word storage")),
        }
    }

    /// Row `y` as `width` indexes, excluding the stride padding.
    ///
    /// # Errors
    ///
    /// Returns [`SurfaceError::OutOfBounds`] when `y` is outside the
    /// surface, and [`SurfaceError::WrongFormat`] for 32-bit formats.
    pub fn index_row(&self, y: usize) -> Result<&[u8], SurfaceError> {
        let (start, end) = self.row_range(y)?;
        match &self.storage {
            Storage::Indexed { data, .. } => Ok(&data[start..end]),
            Storage::Words(_) => Err(wrong_format(self.format, "Indexed8")),
        }
    }

    /// Row `y` as `width` indexes, mutable, excluding the stride
    /// padding.
    ///
    /// # Errors
    ///
    /// Returns [`SurfaceError::OutOfBounds`] when `y` is outside the
    /// surface, and [`SurfaceError::WrongFormat`] for 32-bit formats.
    pub fn index_row_mut(&mut self, y: usize) -> Result<&mut [u8], SurfaceError> {
        let (start, end) = self.row_range(y)?;
        match &mut self.storage {
            Storage::Indexed { data, .. } => Ok(&mut data[start..end]),
            Storage::Words(_) => Err(wrong_format(self.format, "Indexed8")),
        }
    }

    /// Row `y` as `width` words, excluding the stride padding.
    ///
    /// # Errors
    ///
    /// Returns [`SurfaceError::OutOfBounds`] when `y` is outside the
    /// surface, and [`SurfaceError::WrongFormat`] for
    /// [`SurfaceFormat::Indexed8`].
    pub fn word_row(&self, y: usize) -> Result<&[u32], SurfaceError> {
        let (start, end) = self.row_range(y)?;
        match &self.storage {
            Storage::Words(data) => Ok(&data[start..end]),
            Storage::Indexed { .. } => Err(wrong_format(self.format, "32-bit word storage")),
        }
    }

    /// Row `y` as `width` words, mutable, excluding the stride
    /// padding.
    ///
    /// # Errors
    ///
    /// Returns [`SurfaceError::OutOfBounds`] when `y` is outside the
    /// surface, and [`SurfaceError::WrongFormat`] for
    /// [`SurfaceFormat::Indexed8`].
    pub fn word_row_mut(&mut self, y: usize) -> Result<&mut [u32], SurfaceError> {
        let (start, end) = self.row_range(y)?;
        match &mut self.storage {
            Storage::Words(data) => Ok(&mut data[start..end]),
            Storage::Indexed { .. } => Err(wrong_format(self.format, "32-bit word storage")),
        }
    }

    /// The palette index at `(x, y)`.
    ///
    /// # Errors
    ///
    /// Returns [`SurfaceError::OutOfBounds`] for coordinates outside
    /// the surface, and [`SurfaceError::WrongFormat`] for 32-bit
    /// formats.
    pub fn get_index(&self, x: usize, y: usize) -> Result<u8, SurfaceError> {
        let offset = self.offset(x, y)?;
        match &self.storage {
            Storage::Indexed { data, .. } => Ok(data[offset]),
            Storage::Words(_) => Err(wrong_format(self.format, "Indexed8")),
        }
    }

    /// Stores a palette index at `(x, y)`.
    ///
    /// # Errors
    ///
    /// Returns [`SurfaceError::OutOfBounds`] for coordinates outside
    /// the surface, and [`SurfaceError::WrongFormat`] for 32-bit
    /// formats.
    pub fn set_index(&mut self, x: usize, y: usize, index: u8) -> Result<(), SurfaceError> {
        let offset = self.offset(x, y)?;
        match &mut self.storage {
            Storage::Indexed { data, .. } => {
                data[offset] = index;
                Ok(())
            }
            Storage::Words(_) => Err(wrong_format(self.format, "Indexed8")),
        }
    }

    /// The stored word at `(x, y)`, low byte unchanged.
    ///
    /// # Errors
    ///
    /// Returns [`SurfaceError::OutOfBounds`] for coordinates outside
    /// the surface, and [`SurfaceError::WrongFormat`] for
    /// [`SurfaceFormat::Indexed8`].
    pub fn get_word(&self, x: usize, y: usize) -> Result<u32, SurfaceError> {
        let offset = self.offset(x, y)?;
        match &self.storage {
            Storage::Words(data) => Ok(data[offset]),
            Storage::Indexed { .. } => Err(wrong_format(self.format, "32-bit word storage")),
        }
    }

    /// Stores a word at `(x, y)` unchanged.
    ///
    /// # Errors
    ///
    /// Returns [`SurfaceError::OutOfBounds`] for coordinates outside
    /// the surface, and [`SurfaceError::WrongFormat`] for
    /// [`SurfaceFormat::Indexed8`].
    pub fn set_word(&mut self, x: usize, y: usize, word: u32) -> Result<(), SurfaceError> {
        let offset = self.offset(x, y)?;
        match &mut self.storage {
            Storage::Words(data) => {
                data[offset] = word;
                Ok(())
            }
            Storage::Indexed { .. } => Err(wrong_format(self.format, "32-bit word storage")),
        }
    }

    /// The colour at `(x, y)`. Indexed pixels resolve through the
    /// palette; `Rgbx8` words report alpha 255 regardless of the
    /// stored low byte.
    ///
    /// # Errors
    ///
    /// Returns [`SurfaceError::OutOfBounds`] for coordinates outside
    /// the surface.
    pub fn color_at(&self, x: usize, y: usize) -> Result<Rgba, SurfaceError> {
        let offset = self.offset(x, y)?;
        match &self.storage {
            Storage::Indexed { data, palette } => Ok(palette.get(data[offset])),
            Storage::Words(data) => Ok(word_to_rgba(self.format, data[offset])),
        }
    }

    /// The palette of an indexed surface.
    ///
    /// # Errors
    ///
    /// Returns [`SurfaceError::WrongFormat`] for 32-bit formats.
    pub fn palette(&self) -> Result<&Palette, SurfaceError> {
        match &self.storage {
            Storage::Indexed { palette, .. } => Ok(palette),
            Storage::Words(_) => Err(wrong_format(self.format, "Indexed8")),
        }
    }

    /// The palette of an indexed surface, mutable.
    ///
    /// # Errors
    ///
    /// Returns [`SurfaceError::WrongFormat`] for 32-bit formats.
    pub fn palette_mut(&mut self) -> Result<&mut Palette, SurfaceError> {
        match &mut self.storage {
            Storage::Indexed { palette, .. } => Ok(palette),
            Storage::Words(_) => Err(wrong_format(self.format, "Indexed8")),
        }
    }

    /// An owned copy of the palette, unaffected by later palette
    /// edits.
    ///
    /// # Errors
    ///
    /// Returns [`SurfaceError::WrongFormat`] for 32-bit formats.
    pub fn palette_snapshot(&self) -> Result<Palette, SurfaceError> {
        Ok(self.palette()?.clone())
    }

    /// The transparent key, or `None` when the surface has none.
    pub const fn transparent_key(&self) -> Option<TransparentKey> {
        self.transparent_key
    }

    /// Sets the transparent key. An indexed surface takes
    /// [`TransparentKey::Index`]; a 32-bit surface takes
    /// [`TransparentKey::Word`]. Key `0` is a valid key.
    ///
    /// # Errors
    ///
    /// Returns [`SurfaceError::WrongKeyKind`] when the key kind does
    /// not match the surface format, leaving the previous key in
    /// place.
    pub const fn set_transparent_key(&mut self, key: TransparentKey) -> Result<(), SurfaceError> {
        match (self.format, key) {
            (SurfaceFormat::Indexed8, TransparentKey::Index(_))
            | (SurfaceFormat::Rgbx8 | SurfaceFormat::Rgba8, TransparentKey::Word(_)) => {
                self.transparent_key = Some(key);
                Ok(())
            }
            _ => Err(SurfaceError::WrongKeyKind {
                format: self.format,
                key,
            }),
        }
    }

    /// Removes the transparent key.
    pub const fn clear_transparent_key(&mut self) {
        self.transparent_key = None;
    }

    /// Tightly packed RGBA8 bytes: four bytes per pixel in R, G, B,
    /// A order, `width * height` pixels in the requested row order.
    /// Stride padding and the transparent key do not affect the
    /// bytes; `Rgbx8` pixels are written with alpha 255.
    ///
    /// # Errors
    ///
    /// Returns [`SurfaceError::SizeOverflow`] when the packed size
    /// cannot be computed.
    pub fn to_rgba8(&self, order: RowOrder) -> Result<Vec<u8>, SurfaceError> {
        let capacity = self
            .width
            .checked_mul(self.height)
            .and_then(|pixels| pixels.checked_mul(4))
            .ok_or(SurfaceError::SizeOverflow)?;
        let mut output = Vec::with_capacity(capacity);
        for row_index in 0..self.height {
            let y = match order {
                RowOrder::TopFirst => row_index,
                RowOrder::BottomFirst => self.height - 1 - row_index,
            };
            let (start, end) = self.row_range(y)?;
            match &self.storage {
                Storage::Indexed { data, palette } => {
                    for &index in &data[start..end] {
                        let colour = palette.get(index);
                        output.extend_from_slice(&[colour.r, colour.g, colour.b, colour.a]);
                    }
                }
                Storage::Words(data) => {
                    for &word in &data[start..end] {
                        let colour = word_to_rgba(self.format, word);
                        output.extend_from_slice(&[colour.r, colour.g, colour.b, colour.a]);
                    }
                }
            }
        }
        Ok(output)
    }

    fn offset(&self, x: usize, y: usize) -> Result<usize, SurfaceError> {
        if x >= self.width || y >= self.height {
            return Err(SurfaceError::OutOfBounds {
                x,
                y,
                width: self.width,
                height: self.height,
            });
        }
        y.checked_mul(self.stride)
            .and_then(|base| base.checked_add(x))
            .ok_or(SurfaceError::SizeOverflow)
    }

    fn row_range(&self, y: usize) -> Result<(usize, usize), SurfaceError> {
        if y >= self.height {
            return Err(SurfaceError::OutOfBounds {
                x: 0,
                y,
                width: self.width,
                height: self.height,
            });
        }
        let start = y
            .checked_mul(self.stride)
            .ok_or(SurfaceError::SizeOverflow)?;
        let end = start
            .checked_add(self.width)
            .ok_or(SurfaceError::SizeOverflow)?;
        Ok((start, end))
    }
}

const fn wrong_format(actual: SurfaceFormat, expected: &'static str) -> SurfaceError {
    SurfaceError::WrongFormat { expected, actual }
}

const fn check_stride(width: usize, stride: usize) -> Result<(), SurfaceError> {
    if stride < width {
        Err(SurfaceError::StrideTooSmall { stride, width })
    } else {
        Ok(())
    }
}

fn storage_len(stride: usize, height: usize) -> Result<usize, SurfaceError> {
    stride.checked_mul(height).ok_or(SurfaceError::SizeOverflow)
}

const fn word_to_rgba(format: SurfaceFormat, word: u32) -> Rgba {
    let mut colour = Rgba::from_word(word);
    if !format.has_alpha() {
        colour.a = 255;
    }
    colour
}
