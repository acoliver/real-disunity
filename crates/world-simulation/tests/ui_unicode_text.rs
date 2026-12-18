//! Simple left-to-right text beyond Latin-1 (#471): typographic punctuation, Greek and math
//! symbols are accepted when the font covers them, and text that needs shaping is refused.
//! The font is synthetic (no external font data): ASCII, ñ, ó, ’, —, Δ and ≤ map to a 600-unit
//! glyph, the space to a 300-unit empty glyph. Ж is deliberately unmapped.
#![cfg(feature = "ui")]
mod ui_font;

use glam::{UVec2, Vec2};
use worldrunner_world_simulation::ui::contribution::extract_ui;
use worldrunner_world_simulation::ui::{
    Canvas, CanvasMode, FontBook, GlyphRaster, RectTransform, TextReject, TextRun, TextSpan,
    UiDrawLimits, UiDrawList, UiError, UiLimits, UiLinkId, UiOrder, UiRect, UiTextEffect,
    UiTextField, UiTextPlacement,
};
use worldrunner_world_simulation::{ComponentDesc, ObjectDesc, World, WorldSettings};

/// Twelve pixels per glyph and six per space at size 20.
const GLYPH: f32 = 12.;
const SPACE: f32 = 6.;
const COVERED: [&str; 4] = ["cañón", "reader’s guide", "A — B", "Δx ≤ 2"];

fn font_bytes() -> Vec<u8> {
    let mut mapping: Vec<(u16, u16)> = (32_u16..=126)
        .map(|c| (c, if c == 32 { 2 } else { 1 }))
        .collect();
    for c in ['ñ', 'ó', '’', '—', 'Δ', '≤'] {
        mapping.push((u16::try_from(u32::from(c)).unwrap(), 1));
    }
    mapping.sort_unstable();
    ui_font::assemble_with(
        &[Vec::new(), ui_font::glyph(1), Vec::new()],
        1200,
        -300,
        vec![(*b"cmap", ui_font::cmap_with(&mapping))],
    )
}

fn fixture(text: &str) -> (FontBook, TextRun) {
    let mut fonts = FontBook::new(UiLimits::default()).unwrap();
    let id = fonts.register(font_bytes()).unwrap();
    (
        fonts,
        TextRun {
            text: text.into(),
            font_size: 20.,
            ..TextRun::new(id)
        },
    )
}

fn advance(text: &str) -> f32 {
    text.chars()
        .map(|c| if c == ' ' { SPACE } else { GLYPH })
        .sum()
}

fn visible(text: &str) -> usize {
    text.chars().filter(|c| *c != ' ').count()
}

/// Layout lines and measured lines for `text` at `width`, which must agree.
fn lines(text: &str, width: f32) -> Vec<(String, f32)> {
    let (fonts, run) = fixture(text);
    let size = Vec2::new(width, 400.);
    let measured = fonts.measure(&run, size).unwrap();
    let layout = fonts.layout(&run, size, GlyphRaster::default()).unwrap();
    assert_eq!(measured.lines, layout.lines, "{text:?} at {width}");
    assert_eq!(layout.glyphs.len(), visible(text));
    layout
        .lines
        .iter()
        .map(|l| (l.source(text).unwrap().to_string(), l.width))
        .collect()
}

fn canvas_quads(text: &str, width: f32) -> usize {
    let mut world = World::new(WorldSettings::default()).unwrap();
    let (fonts, run) = fixture(text);
    let canvas = world.create_object(ObjectDesc::default()).unwrap();
    for desc in [
        ComponentDesc::RectTransform(RectTransform {
            size_delta: Vec2::new(width, 400.),
            ..Default::default()
        }),
        ComponentDesc::Canvas(Canvas {
            mode: CanvasMode::ScreenSpaceOverlay,
            ..Default::default()
        }),
        ComponentDesc::Text(run),
    ] {
        world.add_component(canvas, desc).unwrap();
    }
    let ui = extract_ui(&world, &fonts, [800, 600]).unwrap();
    assert_eq!(ui.texts.len(), 1, "{text:?}");
    ui.texts[0].quads.len()
}

fn draw_list_draws(text: &str, width: f32) -> usize {
    let (fonts, run) = fixture(text);
    let mut list = UiDrawList::new(
        UVec2::new(800, 600),
        &fonts,
        UiOrder {
            layer: 0,
            order: 0,
            first_hierarchy: 0,
        },
        UiDrawLimits::default(),
    )
    .unwrap();
    list.text(
        &run,
        UiTextPlacement::new(UiRect::new(0., 0., width, 400.)),
        UiTextEffect::None,
    )
    .unwrap();
    list.finish().unwrap().draws.len()
}

#[test]
fn covered_text_measures_on_one_line_when_wide() {
    for text in COVERED {
        assert_eq!(
            lines(text, 400.),
            [(text.to_string(), advance(text))],
            "{text:?}"
        );
    }
}

#[test]
fn covered_text_wraps_at_word_boundaries_with_matching_advances() {
    let wrapped = [
        ("cañón", 40., vec!["cañ", "ón"]),
        ("reader’s guide", 100., vec!["reader’s", "guide"]),
        ("A — B", 20., vec!["A", "—", "B"]),
        ("Δx ≤ 2", 29., vec!["Δx", "≤", "2"]),
    ];
    for (text, width, words) in wrapped {
        let got = lines(text, width);
        let (sources, widths): (Vec<_>, Vec<_>) = got.into_iter().unzip();
        assert_eq!(sources, words, "{text:?}");
        let expected: Vec<f32> = words.iter().map(|w| advance(w)).collect();
        assert_eq!(widths, expected, "{text:?}");
    }
}

#[test]
fn canvas_and_draw_list_present_the_same_glyphs_as_the_font_book() {
    for text in COVERED {
        for width in [400., 40.] {
            let expected = visible(text);
            assert_eq!(canvas_quads(text, width), expected, "{text:?} at {width}");
            assert_eq!(
                draw_list_draws(text, width),
                expected,
                "{text:?} at {width}"
            );
        }
    }
}

#[test]
fn spans_and_links_across_multibyte_characters_slice_back_to_the_text() {
    let text = "reader’s guide — Δx ≤ 2";
    let (fonts, mut run) = fixture(text);
    let words: Vec<_> = ["reader’s", "—", "Δx ≤"]
        .into_iter()
        .enumerate()
        .map(|(i, word)| {
            let start = text.find(word).unwrap();
            (
                word,
                TextSpan {
                    range: start..start + word.len(),
                    color: [1., 0., 0., 1.],
                    link: Some(UiLinkId(u32::try_from(i).unwrap())),
                },
            )
        })
        .collect();
    run.spans = words.iter().map(|(_, s)| s.clone()).collect();
    let layout = fonts
        .layout(&run, Vec2::new(60., 400.), GlyphRaster::default())
        .unwrap();
    for (word, span) in &words {
        assert_eq!(text.get(span.range.clone()), Some(*word));
        let linked: String = layout
            .glyphs
            .iter()
            .filter(|g| g.link == span.link)
            .map(|g| g.character)
            .collect();
        assert_eq!(linked, word.replace(' ', ""));
    }
    for line in &layout.lines {
        assert!(line.source(text).is_ok());
        assert!(text.is_char_boundary(line.next_byte));
    }
}

#[test]
fn spans_inside_a_multibyte_character_are_refused() {
    let (fonts, mut run) = fixture("A — B");
    run.spans = vec![TextSpan {
        range: 2..3,
        color: [1.; 4],
        link: None,
    }];
    assert_eq!(
        fonts.measure(&run, Vec2::splat(100.)),
        Err(UiError::InvalidText)
    );
}

#[test]
fn missing_glyphs_and_unshaped_text_report_distinct_errors() {
    let cases = [
        ("Ж", UiError::MissingGlyph('Ж')),
        ("e\u{301}", UiError::UnsupportedShaping('\u{301}')),
        ("שלום", UiError::UnsupportedShaping('ש')),
        ("a\u{200d}b", UiError::UnsupportedShaping('\u{200d}')),
        ("a\u{200c}b", UiError::UnsupportedShaping('\u{200c}')),
        ("a\u{202e}b", UiError::UnsupportedShaping('\u{202e}')),
        ("\u{627}", UiError::UnsupportedShaping('\u{627}')),
        ("\u{e01}", UiError::UnsupportedShaping('\u{e01}')),
        ("\u{905}", UiError::UnsupportedShaping('\u{905}')),
        ("a\u{fe0f}", UiError::UnsupportedShaping('\u{fe0f}')),
        ("\u{e000}", UiError::UnsupportedShaping('\u{e000}')),
        ("\t", UiError::UnsupportedShaping('\t')),
    ];
    for (text, error) in cases {
        let (fonts, run) = fixture(text);
        assert_eq!(
            fonts.measure(&run, Vec2::splat(100.)),
            Err(error),
            "{text:?}"
        );
    }
}

#[test]
fn an_ascii_only_font_reports_missing_glyphs_for_admitted_scalars() {
    let mut fonts = FontBook::new(UiLimits::default()).unwrap();
    let id = fonts.register(ui_font::font()).unwrap();
    for (text, missing) in [("reader’s", '’'), ("A — B", '—'), ("Δx", 'Δ')] {
        let run = TextRun {
            text: text.into(),
            ..TextRun::new(id)
        };
        assert_eq!(
            fonts.measure(&run, Vec2::splat(100.)),
            Err(UiError::MissingGlyph(missing)),
            "{text:?}"
        );
    }
}

#[test]
fn the_documented_ranges_are_admitted_and_report_font_coverage() {
    for c in [
        '\u{100}', '\u{24f}', '\u{1e00}', '\u{3b1}', '\u{416}', '\u{2010}', '\u{2027}', '\u{2030}',
        '\u{205e}', '\u{2070}', '\u{20ac}', '\u{2122}', '\u{2190}', '\u{2200}', '\u{2300}',
        '\u{2500}', '\u{25a0}', '\u{2600}',
    ] {
        let text = c.to_string();
        let (fonts, run) = fixture(&text);
        assert_eq!(
            fonts.measure(&run, Vec2::splat(100.)),
            Err(UiError::MissingGlyph(c)),
            "U+{:04X}",
            u32::from(c)
        );
    }
    for c in [
        '\u{200b}', '\u{200f}', '\u{2028}', '\u{2029}', '\u{202a}', '\u{2060}', '\u{2066}',
        '\u{2069}', '\u{20d0}', '\u{1ab0}', '\u{1dc0}', '\u{fe20}', '\u{fe00}', '\u{36f}',
    ] {
        let text = c.to_string();
        let (fonts, run) = fixture(&text);
        assert_eq!(
            fonts.measure(&run, Vec2::splat(100.)),
            Err(UiError::UnsupportedShaping(c)),
            "U+{:04X}",
            u32::from(c)
        );
    }
}

#[test]
fn single_line_fields_accept_simple_scalars_and_refuse_newlines_and_combining_marks() {
    let (fonts, run) = fixture("A — B");
    let field = UiTextField::new(run.clone(), 20, &fonts).unwrap();
    assert_eq!(field.value(), "A — B");
    for (text, error) in [
        ("A\nB", UiError::UnsupportedShaping('\n')),
        ("e\u{301}", UiError::UnsupportedShaping('\u{301}')),
        ("Ж", UiError::MissingGlyph('Ж')),
    ] {
        let attempt = UiTextField::new(
            TextRun {
                text: text.into(),
                ..run.clone()
            },
            20,
            &fonts,
        );
        assert_eq!(attempt.err(), Some(TextReject::Font(error)), "{text:?}");
    }
}
