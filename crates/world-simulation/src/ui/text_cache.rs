//! Bounded resource reuse owned by the font book, independent of world mutations.
use super::{GlyphRaster, TextLayout, TextRun, UiError, UiLimits};
use glam::Vec2;
use std::collections::VecDeque;
use std::sync::Arc;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct TextCacheStats {
    /// Successful layout misses, including empty text.
    pub layouts: u64,
    /// Successful misses producing nonempty glyph coverage.
    pub atlas_builds: u64,
}

struct Entry {
    run: TextRun,
    size: Vec2,
    raster: GlyphRaster,
    layout: Arc<TextLayout>,
    characters: usize,
}
#[derive(Default)]
pub(super) struct TextCache {
    entries: VecDeque<Entry>,
    characters: usize,
    pixels: usize,
    pub stats: TextCacheStats,
}
impl TextCache {
    pub fn layout(
        &mut self,
        run: &TextRun,
        size: Vec2,
        raster: GlyphRaster,
        limits: UiLimits,
        build: impl FnOnce() -> Result<TextLayout, UiError>,
    ) -> Result<Arc<TextLayout>, UiError> {
        if let Some(entry) = self
            .entries
            .iter()
            .find(|e| e.run == *run && e.size == size && e.raster == raster)
        {
            return Ok(entry.layout.clone());
        }
        let layout = Arc::new(build()?);
        let characters = run.text.chars().count().max(1);
        let pixels = layout.atlas.alpha.len();
        if characters > limits.max_glyphs {
            return Err(UiError::GlyphLimit);
        }
        if pixels > limits.max_atlas_pixels {
            return Err(UiError::AtlasLimit);
        }
        while self
            .characters
            .checked_add(characters)
            .ok_or(UiError::GlyphLimit)?
            > limits.max_glyphs
            || self.pixels.checked_add(pixels).ok_or(UiError::AtlasLimit)? > limits.max_atlas_pixels
        {
            // Empty entries imply both totals are zero because each total counts only entries.
            let Some(entry) = self.entries.pop_front() else {
                break;
            };
            self.characters -= entry.characters;
            self.pixels -= entry.layout.atlas.alpha.len();
        }
        self.stats.layouts += 1;
        self.stats.atlas_builds += u64::from(!layout.atlas.alpha.is_empty());
        self.characters += characters;
        self.pixels += pixels;
        self.entries.push_back(Entry {
            run: run.clone(),
            size,
            raster,
            layout: layout.clone(),
            characters,
        });
        Ok(layout)
    }
}
