use super::{
    FontId, GlyphAtlas, GlyphRaster, UiError, UiLimits, atlas::AtlasBuilder, fonts::RegisteredFont,
    positioning::ScaledPairs, text_metrics, wrap,
};
use ab_glyph::{Font, FontArc, PxScale, ScaleFont, point};
use glam::{UVec2, Vec2};
use std::ops::Range;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum HorizontalAlign {
    #[default]
    Left,
    Center,
    Right,
}
impl HorizontalAlign {
    pub(super) fn factor(self) -> f32 {
        match self {
            Self::Left => 0.,
            Self::Center => 0.5,
            Self::Right => 1.,
        }
    }
}
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum VerticalAlign {
    #[default]
    Top,
    Middle,
    Bottom,
}
impl VerticalAlign {
    pub(super) fn factor(self) -> f32 {
        match self {
            Self::Top => 0.,
            Self::Middle => 0.5,
            Self::Bottom => 1.,
        }
    }
}

/// Unity's `HorizontalWrapMode`: wrap lines at word boundaries inside the rectangle, or keep
/// each line whole however wide it is.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum HorizontalOverflow {
    #[default]
    Wrap,
    Overflow,
}
/// Unity's `VerticalWrapMode`: drop the lines that do not fit the rectangle's height, or keep
/// them all.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum VerticalOverflow {
    #[default]
    Truncate,
    Overflow,
}

/// Caller-chosen identity, unique among the link spans of one text run.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct UiLinkId(pub u32);

/// A styled UTF-8 byte range. Ranges must be ordered, disjoint and on character boundaries.
/// Colour multiplies the run tint. No synthetic weight or font substitution is applied.
#[derive(Clone, Debug, PartialEq)]
pub struct TextSpan {
    pub range: Range<usize>,
    pub color: [f32; 4],
    pub link: Option<UiLinkId>,
}

/// Text with word wrapping. `font_size` is pixels per em. Contributions clip to the rectangle;
/// overflow modes decide which lines are laid out.
#[derive(Clone, Debug, PartialEq)]
pub struct TextRun {
    pub enabled: bool,
    pub font: FontId,
    pub text: String,
    pub font_size: f32,
    pub color: [f32; 4],
    pub spans: Vec<TextSpan>,
    /// Baseline distance in logical pixels; `None` uses font metrics and `line_spacing`.
    pub line_height: Option<f32>,
    /// Extra logical pixels after each explicit newline, excluding the last line.
    pub paragraph_spacing: f32,
    pub horizontal: HorizontalAlign,
    pub vertical: VerticalAlign,
    pub line_spacing: f32,
    pub horizontal_overflow: HorizontalOverflow,
    pub vertical_overflow: VerticalOverflow,
    /// Unity enables rich text by default. Text without markup lays out the same either way, so
    /// only markup in rich text is rejected.
    pub rich_text: bool,
}
impl TextRun {
    pub fn new(font: FontId) -> Self {
        Self {
            enabled: true,
            font,
            text: String::new(),
            font_size: 14.,
            color: [1.; 4],
            spans: Vec::new(),
            line_height: None,
            paragraph_spacing: 0.,
            horizontal: HorizontalAlign::Left,
            vertical: VerticalAlign::Top,
            line_spacing: 1.,
            horizontal_overflow: HorizontalOverflow::Wrap,
            vertical_overflow: VerticalOverflow::Truncate,
            rich_text: true,
        }
    }
    /// Selects a UTF-8 byte substring and clips/rebases its structured spans.
    pub fn substring(&self, range: Range<usize>) -> Result<Self, UiError> {
        self.validate()?;
        let text = self.text.get(range.clone()).ok_or(UiError::InvalidText)?;
        let mut result = self.clone();
        result.text = text.into();
        result.spans = self
            .spans
            .iter()
            .filter_map(|span| {
                let start = span.range.start.max(range.start);
                let end = span.range.end.min(range.end);
                (start < end).then(|| TextSpan {
                    range: start - range.start..end - range.start,
                    color: span.color,
                    link: span.link,
                })
            })
            .collect();
        Ok(result)
    }
    pub(crate) fn validate(&self) -> Result<(), UiError> {
        if !(1. ..=512.).contains(&self.font_size)
            || !(0.01..=16.).contains(&self.line_spacing)
            || self.line_height.is_some_and(|h| !h.is_finite() || h <= 0.)
            || !self.paragraph_spacing.is_finite()
            || self.paragraph_spacing < 0.
            || self.color.iter().any(|v| !(0. ..=1.).contains(v))
        {
            return Err(UiError::InvalidText);
        }
        if self.text.len() > 65536 {
            return Err(UiError::GlyphLimit);
        }
        if self.rich_text && self.text.contains('<') {
            return Err(UiError::UnsupportedRichText);
        }
        if let Some(c) = self
            .text
            .chars()
            .find(|&c| c != '\n' && c != '\r' && !simple_scalar(c))
        {
            return Err(UiError::UnsupportedShaping(c));
        }
        self.validate_spans()
    }
    fn validate_spans(&self) -> Result<(), UiError> {
        let mut end = 0;
        let mut links = std::collections::BTreeSet::new();
        for span in &self.spans {
            if span.range.start < end
                || span.range.start >= span.range.end
                || self.text.get(span.range.clone()).is_none()
                || span.color.iter().any(|v| !(0. ..=1.).contains(v))
                || span.link.is_some_and(|id| !links.insert(id))
            {
                return Err(UiError::InvalidText);
            }
            end = span.range.end;
        }
        Ok(())
    }
    fn span(&self, byte: usize) -> Option<&TextSpan> {
        let index = self.spans.partition_point(|s| s.range.end <= byte);
        self.spans.get(index).filter(|s| s.range.contains(&byte))
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct GlyphLayout {
    pub character: char,
    pub color: [f32; 4],
    pub link: Option<UiLinkId>,
    pub glyph_id: u16,
    pub origin: Vec2,
    /// Local X-right/Y-up coordinates measured from rectangle bottom-left.
    pub rect_min: Vec2,
    pub rect_max: Vec2,
    /// Atlas pixel rectangle, top-left origin.
    pub atlas_min: UVec2,
    pub atlas_size: UVec2,
}
#[derive(Clone, Debug, PartialEq)]
pub struct LineMetrics {
    pub width: f32,
    pub baseline: f32,
    /// Original UTF-8 bytes, excluding LF and consumed wrap spaces. CR is ignored.
    pub source_range: Range<usize>,
    /// First byte after the line separator, or the input length.
    pub next_byte: usize,
}
impl LineMetrics {
    pub fn source<'a>(&self, text: &'a str) -> Result<&'a str, UiError> {
        text.get(self.source_range.clone())
            .ok_or(UiError::InvalidText)
    }
}
#[derive(Clone, Debug, PartialEq)]
pub struct TextLayout {
    /// Full pre-truncation extent, suitable for a scroll content's fixed height.
    pub content_height: f32,
    pub lines: Vec<LineMetrics>,
    pub glyphs: Vec<GlyphLayout>,
    pub atlas: GlyphAtlas,
}
/// Whether `c` is drawn as one glyph per scalar, left to right, with no shaping. Layout places
/// each such scalar by its own advance, so text made only of them needs no ligature, joining,
/// reordering or mark attachment. Whether the font covers the scalar is a separate check
/// (`MissingGlyph`). LF and CR are not simple scalars; callers handle them as line separators.
///
/// Admitted: printable ASCII, space, Latin-1 U+00A0..=U+00FF, Latin Extended-A/B and Additional,
/// Greek and Cyrillic letters, the General Punctuation quotes, dashes and bullets, superscripts,
/// subscripts, currency, letterlike symbols, number forms, arrows, mathematical operators,
/// miscellaneous technical, box drawing, blocks, geometric shapes and miscellaneous symbols.
/// Everything else is refused, including combining marks, variation selectors, joiners,
/// zero-width and bidirectional controls, right-to-left and complex scripts, and private use.
pub(super) fn simple_scalar(c: char) -> bool {
    matches!(c,
        ' '..='~'
        | '\u{a0}'..='\u{24f}'
        | '\u{370}'..='\u{482}'
        | '\u{48a}'..='\u{4ff}'
        | '\u{1e00}'..='\u{1eff}'
        | '\u{2010}'..='\u{2027}'
        | '\u{2030}'..='\u{205e}'
        | '\u{2070}'..='\u{20cf}'
        | '\u{2100}'..='\u{23ff}'
        | '\u{2500}'..='\u{26ff}')
}
/// Unity font sizes are pixels per em; `ab_glyph` scales by ascent minus descent.
pub(super) fn scale(font: &FontArc, font_size: f32) -> Result<PxScale, UiError> {
    let em = font.units_per_em().ok_or(UiError::InvalidFont)?;
    let scale = font_size * font.height_unscaled() / em;
    if !scale.is_finite() || scale <= 0. {
        return Err(UiError::InvalidFont);
    }
    Ok(PxScale::from(scale))
}

pub(super) fn measure(
    registered: &RegisteredFont,
    run: &TextRun,
    size: Vec2,
    limits: UiLimits,
) -> Result<text_metrics::TextMeasurement, UiError> {
    let scaled = registered
        .font
        .as_scaled(scale(&registered.font, run.font_size)?);
    let face = ttf_parser::Face::parse(registered.font.font_data(), 0)
        .map_err(|_| UiError::InvalidFont)?;
    let pairs = registered.positioning.scaled(&face, run.font_size);
    let mut run = run.clone();
    run.vertical_overflow = VerticalOverflow::Overflow;
    let placed = text_metrics::place(&scaled, pairs, &run, size, limits)?;
    Ok(text_metrics::TextMeasurement {
        width: placed.metrics.iter().map(|l| l.width).fold(0., f32::max),
        height: placed.content_height,
        lines: placed.metrics,
    })
}

pub(super) fn layout(
    registered: &RegisteredFont,
    run: &TextRun,
    size: Vec2,
    limits: UiLimits,
    raster: GlyphRaster,
) -> Result<TextLayout, UiError> {
    let font = &registered.font;
    let scaled = font.as_scaled(scale(font, run.font_size)?);
    let face = ttf_parser::Face::parse(font.font_data(), 0).map_err(|_| UiError::InvalidFont)?;
    let pairs = registered.positioning.scaled(&face, run.font_size);
    let placed = text_metrics::place(&scaled, pairs, run, size, limits)?;
    let mut atlas = AtlasBuilder::new(limits);
    let mut glyphs = Vec::new();
    let mut builder = LineBuilder {
        atlas: &mut atlas,
        glyphs: &mut glyphs,
        raster,
    };
    for (line, metrics) in placed.lines.iter().zip(&placed.metrics) {
        layout_line(
            &mut builder,
            registered,
            pairs,
            run,
            line,
            Vec2::new(size.x, metrics.baseline),
        )?;
    }
    Ok(TextLayout {
        content_height: placed.content_height,
        lines: placed.metrics,
        glyphs,
        atlas: atlas.finish(),
    })
}

struct LineBuilder<'a> {
    atlas: &'a mut AtlasBuilder,
    glyphs: &'a mut Vec<GlyphLayout>,
    raster: GlyphRaster,
}

fn layout_line(
    builder: &mut LineBuilder<'_>,
    registered: &RegisteredFont,
    pairs: ScaledPairs<'_>,
    run: &TextRun,
    line: &wrap::Line,
    extent: Vec2,
) -> Result<(), UiError> {
    let font = registered
        .font
        .as_scaled(scale(&registered.font, run.font_size)?);
    let mut x = (extent.x - line.width) * run.horizontal.factor();
    let mut previous: Option<ab_glyph::GlyphId> = None;
    for &(byte, c) in &line.characters {
        let id = font.glyph_id(c);
        if let Some(previous) = previous {
            x += pairs.x_advance(previous.0, id.0)?;
        }
        let glyph = id.with_scale_and_position(font.scale(), point(x, -extent.y));
        if registered.empty_glyphs.binary_search(&id.0).is_err()
            && let Some(outlined) = font.font.outline_glyph(glyph)
            && let Some(mut glyph) = raster(
                builder.atlas,
                &outlined,
                c,
                Vec2::new(x, extent.y),
                builder.raster,
                font.font,
            )?
        {
            if let Some(span) = run.span(byte) {
                glyph.color = span.color;
                glyph.link = span.link;
            }
            builder.glyphs.push(glyph);
        }
        x += font.h_advance(id);
        previous = Some(id);
    }
    Ok(())
}

fn raster(
    atlas: &mut AtlasBuilder,
    glyph: &ab_glyph::OutlinedGlyph,
    character: char,
    origin: Vec2,
    raster: GlyphRaster,
    font: &FontArc,
) -> Result<Option<GlyphLayout>, UiError> {
    let bounds = glyph.px_bounds();
    let min = Vec2::new(bounds.min.x, bounds.min.y);
    let max = Vec2::new(bounds.max.x, bounds.max.y);
    if max.cmple(min).any() {
        return Ok(None);
    }
    let padding = UVec2::splat(raster.padding).as_vec2();
    let (min, max) = (min - padding, max + padding);
    let (atlas_min, atlas_size) = match raster.mode {
        super::RenderMode::Coverage => atlas.insert(glyph, min, max)?,
        super::RenderMode::Sdf => atlas.insert_distance(font, glyph, min, max, raster.padding)?,
    };
    Ok(Some(GlyphLayout {
        character,
        color: [1.; 4],
        link: None,
        origin,
        glyph_id: glyph.glyph().id.0,
        rect_min: Vec2::new(min.x, -max.y),
        rect_max: Vec2::new(max.x, -min.y),
        atlas_min,
        atlas_size,
    }))
}
