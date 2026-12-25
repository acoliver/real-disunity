use super::positioning::PairPositioning;
use super::text_cache::{TextCache, TextCacheStats};
use super::{FontId, GlyphRaster, RenderMode, TextLayout, TextMeasurement, TextRun, UiError};
use ab_glyph::FontArc;
use glam::Vec2;
use std::collections::BTreeMap;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex};
static NEXT_BOOK: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
static NEXT_FONT: AtomicU32 = AtomicU32::new(0);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct UiLimits {
    pub max_fonts: u32,
    pub max_font_bytes: usize,
    pub max_glyphs: usize,
    pub max_atlas_side: u32,
    pub max_atlas_pixels: usize,
}
impl Default for UiLimits {
    fn default() -> Self {
        Self {
            max_fonts: 16,
            max_font_bytes: 8 * 1024 * 1024,
            max_glyphs: 4096,
            max_atlas_side: 2048,
            max_atlas_pixels: 4 * 1024 * 1024,
        }
    }
}

#[derive(Clone, Debug)]
pub(super) struct RegisteredFont {
    pub font: FontArc,
    pub positioning: PairPositioning,
    pub empty_glyphs: Arc<[u16]>,
}

pub struct FontBook {
    identity: u64,
    fonts: BTreeMap<FontId, RegisteredFont>,
    bytes: usize,
    cache: Mutex<TextCache>,
    pub(super) limits: UiLimits,
}
impl FontBook {
    pub(super) fn identity(&self) -> u64 {
        self.identity
    }

    pub fn limits(&self) -> UiLimits {
        self.limits
    }
    pub fn new(limits: UiLimits) -> Result<Self, UiError> {
        if limits.max_fonts == 0
            || limits.max_font_bytes == 0
            || limits.max_glyphs == 0
            || limits.max_glyphs > 65536
            || limits.max_atlas_side == 0
            || limits.max_atlas_side > 16384
            || limits.max_atlas_pixels == 0
            || limits.max_atlas_pixels > 64 * 1024 * 1024
        {
            return Err(UiError::InvalidText);
        }
        Ok(Self {
            identity: NEXT_BOOK.fetch_add(1, Ordering::Relaxed),
            fonts: BTreeMap::new(),
            bytes: 0,
            cache: Mutex::default(),
            limits,
        })
    }
    /// Takes owned SFNT bytes. Parsing and limits are checked before publication.
    pub fn register(&mut self, bytes: Vec<u8>) -> Result<FontId, UiError> {
        let total = self
            .bytes
            .checked_add(bytes.len())
            .ok_or(UiError::FontLimit)?;
        let index = u32::try_from(self.fonts.len()).map_err(|_| UiError::FontLimit)?;
        if index >= self.limits.max_fonts || total > self.limits.max_font_bytes {
            return Err(UiError::FontLimit);
        }
        let empty_glyphs = super::font_data::validate(&bytes)?;
        let face = ttf_parser::Face::parse(&bytes, 0).map_err(|_| UiError::InvalidFont)?;
        let positioning = PairPositioning::new(&face)?;
        let total = total
            .checked_add(positioning.storage_bytes())
            .and_then(|total| total.checked_add(empty_glyphs.len() * size_of::<u16>()))
            .ok_or(UiError::FontLimit)?;
        if total > self.limits.max_font_bytes {
            return Err(UiError::FontLimit);
        }
        let font = FontArc::try_from_vec(bytes).map_err(|_| UiError::InvalidFont)?;
        let id = FontId(
            NEXT_FONT
                .fetch_update(Ordering::Relaxed, Ordering::Relaxed, |v| v.checked_add(1))
                .map_err(|_| UiError::FontLimit)?,
        );
        self.fonts.insert(
            id,
            RegisteredFont {
                font,
                positioning,
                empty_glyphs: empty_glyphs.into(),
            },
        );
        self.bytes = total;
        self.identity = NEXT_BOOK.fetch_add(1, Ordering::Relaxed);
        Ok(id)
    }
    pub(super) fn validate_single_line(&self, run: &TextRun) -> Result<(), UiError> {
        use ab_glyph::Font;
        run.validate()?;
        let font = self
            .fonts
            .get(&run.font)
            .ok_or(UiError::MissingFont(run.font))?;
        for c in run.text.chars() {
            if c == '\n' || c == '\r' || !super::text::simple_scalar(c) {
                return Err(UiError::UnsupportedShaping(c));
            }
            if font.font.glyph_id(c).0 == 0 {
                return Err(UiError::MissingGlyph(c));
            }
        }
        Ok(())
    }
    pub(super) fn field_font(&self, id: FontId) -> Result<RegisteredFont, UiError> {
        self.fonts.get(&id).cloned().ok_or(UiError::MissingFont(id))
    }
    pub fn cache_stats(&self) -> TextCacheStats {
        self.cache
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .stats
    }
    /// Measures full metric content without constructing or caching a glyph atlas.
    pub fn measure(&self, run: &TextRun, size: Vec2) -> Result<TextMeasurement, UiError> {
        let font = self.validate_run(run, size)?;
        super::text::measure(font, run, size, self.limits)
    }
    /// Reuses immutable glyphs and coverage until bounded cache eviction.
    /// Longest UTF-8 byte prefix whose unwrapped metric width fits `width`.
    /// Uses one advance/pair pass without cloning prefixes, rasterizing or caching an atlas.
    /// Explicit newlines reset pair state; CR is ignored, as in measurement.
    pub fn fit_prefix(&self, run: &TextRun, width: f32) -> Result<usize, UiError> {
        let font = self.validate_run(run, Vec2::new(width, 0.))?;
        super::text_metrics::fit_prefix(font, run, width)
    }
    /// Coverage or bounded signed-distance rasterization with explicit padding.
    pub fn layout(
        &self,
        run: &TextRun,
        size: Vec2,
        raster: GlyphRaster,
    ) -> Result<Arc<TextLayout>, UiError> {
        let font = self.validate_run(run, size)?;
        if raster.mode == RenderMode::Sdf && (raster.padding == 0 || raster.padding > 127) {
            return Err(UiError::DistanceFieldLimit);
        }
        if raster.padding >= self.limits.max_atlas_side {
            return Err(UiError::AtlasLimit);
        }
        // Layout builds before changing cache state, so a poisoned cache remains usable.
        self.cache
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .layout(run, size, raster, self.limits, || {
                super::text::layout(font, run, size, self.limits, raster)
            })
    }
    fn validate_run(&self, run: &TextRun, size: Vec2) -> Result<&RegisteredFont, UiError> {
        run.validate()?;
        if !size.is_finite() || size.min_element() < 0. {
            return Err(UiError::InvalidRect);
        }
        if run.text.chars().count() > self.limits.max_glyphs {
            return Err(UiError::GlyphLimit);
        }
        self.fonts
            .get(&run.font)
            .ok_or(UiError::MissingFont(run.font))
    }
}
