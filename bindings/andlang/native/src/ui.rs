use std::sync::Arc;
use worldrunner::{
    glam::{UVec2, Vec2},
    scene::{
        gpu::simulation::UiOverlay,
        viewer::{RetainedHost, RetainedUpdate},
    },
    simulation::{ComponentDesc, ObjectDesc, ParentSpace, World, WorldSettings},
    ui::{
        Canvas, CanvasMode, CanvasRenderer, CanvasScale, FontBook, RectTransform, UiExtraUv,
        UiGeometry, UiLayoutRules, UiLimits, UiVertex, contribution::extract_ui_layout,
    },
};

use crate::Widget;

const REFERENCE_WIDTH: f32 = 1280.0;
const REFERENCE_HEIGHT: f32 = 720.0;
const MAX_OVERLAY_QUADS: usize = 10_000;

pub(crate) fn show(host: &mut RetainedHost, widgets: &[Widget]) -> Result<(), String> {
    let viewport = host.size();
    let overlay = build_overlay(widgets, viewport)?;
    host.apply(RetainedUpdate::Ui(Arc::new(overlay)))
        .map_err(|error| error.to_string())
}

/// Width in virtual-canvas pixels using the built-in 5-by-7 arcade glyph metrics.
pub(crate) fn text_width(text: &str, height: i32) -> Result<f32, String> {
    if height <= 0 {
        return Err("text height must be positive".into());
    }
    let mut units = 0_u64;
    let mut last = None;
    for character in text.chars() {
        let character = checked_glyph(character)?;
        units = units
            .checked_add(u64::from(advance_units(character)))
            .ok_or_else(|| "text is too long to measure".to_owned())?;
        last = Some(character);
    }
    if last.is_some_and(|character| character != ' ') {
        units -= 1;
    }
    let width = units as f32 * height as f32 / 7.0;
    if !width.is_finite() {
        return Err("text is too long to measure".into());
    }
    Ok(width)
}

fn viewport_scale(viewport: [u32; 2]) -> Result<f32, String> {
    if viewport.contains(&0) || viewport.iter().any(|dimension| *dimension > 16_384) {
        return Err("UI viewport dimensions must be within 1..=16384".into());
    }
    let width = viewport[0] as f32 / REFERENCE_WIDTH;
    let height = viewport[1] as f32 / REFERENCE_HEIGHT;
    Ok(width.min(height))
}

fn build_overlay(widgets: &[Widget], viewport: [u32; 2]) -> Result<UiOverlay, String> {
    let scale = viewport_scale(viewport)?;
    let mut world = World::new(WorldSettings::default()).map_err(|error| error.to_string())?;
    let root = world
        .create_object(ObjectDesc::default())
        .map_err(|error| error.to_string())?;
    world
        .add_component(root, ComponentDesc::RectTransform(RectTransform::default()))
        .map_err(|error| error.to_string())?;
    world
        .add_component(
            root,
            ComponentDesc::Canvas(Canvas {
                mode: CanvasMode::ScreenSpaceOverlay,
                scale: CanvasScale::Constant(scale),
                ..Canvas::default()
            }),
        )
        .map_err(|error| error.to_string())?;

    let fonts = FontBook::new(UiLimits::default()).map_err(|error| error.to_string())?;
    let mut quad_count = 0;
    for widget in widgets {
        let remaining = MAX_OVERLAY_QUADS - quad_count;
        if let Some((transform, geometry, count)) = widget_geometry(widget, remaining)? {
            quad_count += count;
            add_widget(&mut world, root, transform, geometry)?;
        }
    }

    let layout = world
        .ui_layout(UVec2::from_array(viewport), &UiLayoutRules::default())
        .map_err(|error| error.to_string())?;
    let plan = extract_ui_layout(&world, &fonts, layout).map_err(|error| error.to_string())?;
    UiOverlay::new(plan).map_err(|error| error.to_string())
}

fn widget_geometry(
    widget: &Widget,
    quad_limit: usize,
) -> Result<Option<(RectTransform, Arc<UiGeometry>, usize)>, String> {
    validate_color(widget.rgb)?;
    if widget.text.is_empty() {
        if widget.scale <= 0 || widget.align <= 0 {
            return Err("rectangle widgets require positive width and height".into());
        }
        if quad_limit == 0 {
            return Err(quad_limit_error());
        }
        let width = widget.scale as f32;
        let height = widget.align as f32;
        let geometry = rectangle_geometry(width, height, srgb_color(widget.rgb))?;
        return Ok(Some((
            widget_transform(widget.x as f32, widget.y as f32, width, height),
            geometry,
            1,
        )));
    }

    if !(0..=2).contains(&widget.align) {
        return Err("text alignment must be 0 (left), 1 (center), or 2 (right)".into());
    }
    if widget.scale <= 0 {
        return Err("text height must be positive".into());
    }
    let count = glyph_run_count(&widget.text)?;
    if count > quad_limit {
        return Err(quad_limit_error());
    }
    if count == 0 {
        return Ok(None);
    }
    let height = widget.scale as f32;
    let width = text_width(&widget.text, widget.scale)?;
    let left = match widget.align {
        0 => widget.x as f32,
        1 => widget.x as f32 - width / 2.0,
        2 => widget.x as f32 - width,
        _ => unreachable!(),
    };
    let (vertices, indices, rendered_count) =
        text_mesh(&widget.text, height, srgb_color(widget.rgb))?;
    debug_assert_eq!(count, rendered_count);
    let geometry = Arc::new(UiGeometry::new(vertices, indices).map_err(|error| error.to_string())?);
    Ok(Some((
        widget_transform(left, widget.y as f32, width, height),
        geometry,
        count,
    )))
}

fn quad_limit_error() -> String {
    format!("UI frame exceeds the {MAX_OVERLAY_QUADS}-quad safety limit")
}

fn add_widget(
    world: &mut World,
    root: worldrunner::simulation::ObjectHandle,
    transform: RectTransform,
    geometry: Arc<UiGeometry>,
) -> Result<(), String> {
    let object = world
        .create_object(ObjectDesc::default())
        .map_err(|error| error.to_string())?;
    world
        .add_component(object, ComponentDesc::RectTransform(transform))
        .map_err(|error| error.to_string())?;
    world
        .add_component(
            object,
            ComponentDesc::CanvasRenderer(CanvasRenderer {
                geometry: Some(geometry),
                ..CanvasRenderer::default()
            }),
        )
        .map_err(|error| error.to_string())?;
    world
        .set_parent(object, Some(root), ParentSpace::KeepLocal)
        .map_err(|error| error.to_string())?;
    Ok(())
}

fn widget_transform(left: f32, top: f32, width: f32, height: f32) -> RectTransform {
    RectTransform {
        anchor_min: Vec2::splat(0.5),
        anchor_max: Vec2::splat(0.5),
        pivot: Vec2::new(0.0, 1.0),
        size_delta: Vec2::new(width, height),
        anchored_position: Vec2::new(left - REFERENCE_WIDTH / 2.0, REFERENCE_HEIGHT / 2.0 - top),
    }
}

fn rectangle_geometry(width: f32, height: f32, color: [f32; 4]) -> Result<Arc<UiGeometry>, String> {
    let mut vertices = Vec::new();
    let mut indices = Vec::new();
    append_quad(
        &mut vertices,
        &mut indices,
        [[0.0, -height], [width, -height], [width, 0.0], [0.0, 0.0]],
        color,
    )?;
    UiGeometry::new(vertices, indices)
        .map(Arc::new)
        .map_err(|error| error.to_string())
}

fn text_mesh(
    text: &str,
    height: f32,
    color: [f32; 4],
) -> Result<(Vec<UiVertex>, Vec<u32>, usize), String> {
    let unit = height / 7.0;
    let mut cursor = 0.0;
    let mut vertices = Vec::new();
    let mut indices = Vec::new();
    let mut count = 0;
    for character in text.chars() {
        let character = checked_glyph(character)?;
        let rows = glyph_rows(character);
        for (row, mask) in rows.iter().enumerate() {
            let (runs, run_count) = glyph_row_runs(*mask);
            for (start, end) in runs.into_iter().take(run_count) {
                let left = cursor + start as f32 * unit;
                let bottom = -((row + 1) as f32 * unit);
                let width = (end - start) as f32 * unit;
                append_arcade_run(
                    &mut vertices,
                    &mut indices,
                    left,
                    bottom,
                    width,
                    unit,
                    color,
                )?;
                count += 1;
            }
        }
        cursor += advance_units(character) as f32 * unit;
    }
    Ok((vertices, indices, count))
}

fn glyph_row_runs(mask: u8) -> ([(usize, usize); 5], usize) {
    let mut runs = [(0, 0); 5];
    let mut run_count = 0;
    let mut run_start = None;
    for column in 0_usize..=5 {
        let filled = column < 5 && mask & (1_u8 << (4 - column)) != 0;
        if filled && run_start.is_none() {
            run_start = Some(column);
        } else if !filled && let Some(start) = run_start.take() {
            runs[run_count] = (start, column);
            run_count += 1;
        }
    }
    (runs, run_count)
}

fn glyph_run_count(text: &str) -> Result<usize, String> {
    text.chars().try_fold(0_usize, |count, character| {
        let rows = glyph_rows(checked_glyph(character)?);
        let runs = rows.iter().map(|row| glyph_row_runs(*row).1).sum::<usize>();
        count
            .checked_add(runs)
            .ok_or_else(|| "text contains too many glyph runs".to_owned())
    })
}

fn append_arcade_run(
    vertices: &mut Vec<UiVertex>,
    indices: &mut Vec<u32>,
    left: f32,
    bottom: f32,
    width: f32,
    height: f32,
    color: [f32; 4],
) -> Result<(), String> {
    let right = left + width;
    let top = bottom + height;
    append_quad(
        vertices,
        indices,
        [[left, bottom], [right, bottom], [right, top], [left, top]],
        color,
    )
}

fn append_quad(
    vertices: &mut Vec<UiVertex>,
    indices: &mut Vec<u32>,
    points: [[f32; 2]; 4],
    color: [f32; 4],
) -> Result<(), String> {
    let base = u32::try_from(vertices.len()).map_err(|error| error.to_string())?;
    for (index, [x, y]) in points.into_iter().enumerate() {
        vertices.push(UiVertex {
            position: [x, y, 0.0],
            normal: [0.0, 0.0, 1.0],
            uv: match index {
                0 => [0.0, 0.0],
                1 => [1.0, 0.0],
                2 => [1.0, 1.0],
                _ => [0.0, 1.0],
            },
            color,
            extra_uv: UiExtraUv::default(),
        });
    }
    indices.extend_from_slice(&[base, base + 1, base + 2, base + 2, base + 3, base]);
    Ok(())
}

fn glyph_rows(character: char) -> [u8; 7] {
    let character = character.to_ascii_uppercase();
    match character {
        'A'..='Z' => letter_glyph(character),
        '0'..='9' => digit_glyph(character),
        _ => symbol_glyph(character),
    }
}

fn letter_glyph(character: char) -> [u8; 7] {
    match character {
        'A' => [
            0b01110, 0b10001, 0b10001, 0b11111, 0b10001, 0b10001, 0b10001,
        ],
        'B' => [
            0b11110, 0b10001, 0b10001, 0b11110, 0b10001, 0b10001, 0b11110,
        ],
        'C' => [
            0b01111, 0b10000, 0b10000, 0b10000, 0b10000, 0b10000, 0b01111,
        ],
        'D' => [
            0b11110, 0b10001, 0b10001, 0b10001, 0b10001, 0b10001, 0b11110,
        ],
        'E' => [
            0b11111, 0b10000, 0b10000, 0b11110, 0b10000, 0b10000, 0b11111,
        ],
        'F' => [
            0b11111, 0b10000, 0b10000, 0b11110, 0b10000, 0b10000, 0b10000,
        ],
        'G' => [
            0b01111, 0b10000, 0b10000, 0b10111, 0b10001, 0b10001, 0b01111,
        ],
        'H' => [
            0b10001, 0b10001, 0b10001, 0b11111, 0b10001, 0b10001, 0b10001,
        ],
        'I' => [
            0b11111, 0b00100, 0b00100, 0b00100, 0b00100, 0b00100, 0b11111,
        ],
        'J' => [
            0b00111, 0b00010, 0b00010, 0b00010, 0b10010, 0b10010, 0b01100,
        ],
        'K' => [
            0b10001, 0b10010, 0b10100, 0b11000, 0b10100, 0b10010, 0b10001,
        ],
        'L' => [
            0b10000, 0b10000, 0b10000, 0b10000, 0b10000, 0b10000, 0b11111,
        ],
        'M' => [
            0b10001, 0b11011, 0b10101, 0b10101, 0b10001, 0b10001, 0b10001,
        ],
        'N' => [
            0b10001, 0b11001, 0b10101, 0b10011, 0b10001, 0b10001, 0b10001,
        ],
        'O' => [
            0b01110, 0b10001, 0b10001, 0b10001, 0b10001, 0b10001, 0b01110,
        ],
        'P' => [
            0b11110, 0b10001, 0b10001, 0b11110, 0b10000, 0b10000, 0b10000,
        ],
        'Q' => [
            0b01110, 0b10001, 0b10001, 0b10001, 0b10101, 0b10010, 0b01101,
        ],
        'R' => [
            0b11110, 0b10001, 0b10001, 0b11110, 0b10100, 0b10010, 0b10001,
        ],
        'S' => [
            0b01111, 0b10000, 0b10000, 0b01110, 0b00001, 0b00001, 0b11110,
        ],
        'T' => [
            0b11111, 0b00100, 0b00100, 0b00100, 0b00100, 0b00100, 0b00100,
        ],
        'U' => [
            0b10001, 0b10001, 0b10001, 0b10001, 0b10001, 0b10001, 0b01110,
        ],
        'V' => [
            0b10001, 0b10001, 0b10001, 0b10001, 0b10001, 0b01010, 0b00100,
        ],
        'W' => [
            0b10001, 0b10001, 0b10001, 0b10101, 0b10101, 0b11011, 0b10001,
        ],
        'X' => [
            0b10001, 0b10001, 0b01010, 0b00100, 0b01010, 0b10001, 0b10001,
        ],
        'Y' => [
            0b10001, 0b10001, 0b01010, 0b00100, 0b00100, 0b00100, 0b00100,
        ],
        'Z' => [
            0b11111, 0b00001, 0b00010, 0b00100, 0b01000, 0b10000, 0b11111,
        ],
        _ => unreachable!(),
    }
}

fn digit_glyph(character: char) -> [u8; 7] {
    match character {
        '0' => [
            0b01110, 0b10001, 0b10011, 0b10101, 0b11001, 0b10001, 0b01110,
        ],
        '1' => [
            0b00100, 0b01100, 0b00100, 0b00100, 0b00100, 0b00100, 0b01110,
        ],
        '2' => [
            0b01110, 0b10001, 0b00001, 0b00010, 0b00100, 0b01000, 0b11111,
        ],
        '3' => [
            0b11110, 0b00001, 0b00001, 0b01110, 0b00001, 0b00001, 0b11110,
        ],
        '4' => [
            0b00010, 0b00110, 0b01010, 0b10010, 0b11111, 0b00010, 0b00010,
        ],
        '5' => [
            0b11111, 0b10000, 0b10000, 0b11110, 0b00001, 0b00001, 0b11110,
        ],
        '6' => [
            0b01111, 0b10000, 0b10000, 0b11110, 0b10001, 0b10001, 0b01110,
        ],
        '7' => [
            0b11111, 0b00001, 0b00010, 0b00100, 0b01000, 0b01000, 0b01000,
        ],
        '8' => [
            0b01110, 0b10001, 0b10001, 0b01110, 0b10001, 0b10001, 0b01110,
        ],
        '9' => [
            0b01110, 0b10001, 0b10001, 0b01111, 0b00001, 0b00001, 0b11110,
        ],
        _ => unreachable!(),
    }
}

fn symbol_glyph(character: char) -> [u8; 7] {
    match character {
        ':' => [0, 0b00100, 0b00100, 0, 0b00100, 0b00100, 0],
        '/' => [
            0b00001, 0b00010, 0b00010, 0b00100, 0b01000, 0b01000, 0b10000,
        ],
        '-' => [0, 0, 0, 0b11111, 0, 0, 0],
        '.' => [0, 0, 0, 0, 0, 0b01100, 0b01100],
        '+' => [0, 0b00100, 0b00100, 0b11111, 0b00100, 0b00100, 0],
        '<' => [
            0b00010, 0b00100, 0b01000, 0b10000, 0b01000, 0b00100, 0b00010,
        ],
        '>' => [
            0b01000, 0b00100, 0b00010, 0b00001, 0b00010, 0b00100, 0b01000,
        ],
        '!' => [0b00100, 0b00100, 0b00100, 0b00100, 0b00100, 0, 0b00100],
        '?' => [0b01110, 0b10001, 0b00001, 0b00010, 0b00100, 0, 0b00100],
        ' ' => [0; 7],
        _ => symbol_glyph('?'),
    }
}

fn checked_glyph(character: char) -> Result<char, String> {
    if !character.is_ascii() {
        return Err(format!("UI text supports ASCII only, found {character:?}"));
    }
    Ok(character.to_ascii_uppercase())
}

fn advance_units(character: char) -> u32 {
    if character == ' ' { 4 } else { 6 }
}

fn validate_color(rgb: u32) -> Result<(), String> {
    if rgb > 0x00ff_ffff {
        return Err("widget color must be an sRGB 0xRRGGBB value".into());
    }
    Ok(())
}

fn srgb_color(rgb: u32) -> [f32; 4] {
    let channel = |shift: u32| ((rgb >> shift) & 0xff_u32) as f32 / 255.0;
    [channel(16), channel(8), channel(0), 1.0]
}

#[cfg(test)]
mod tests {
    use super::{
        MAX_OVERLAY_QUADS, build_overlay, glyph_rows, glyph_run_count, text_width, viewport_scale,
        widget_geometry, widget_transform,
    };
    use crate::Widget;
    use worldrunner::glam::Vec2;

    #[test]
    fn text_width_reports_reference_canvas_units_for_angular_glyphs() {
        assert_eq!(text_width("A A", 70).unwrap(), 150.0);
        assert_eq!(text_width("a a", 70).unwrap(), 150.0);
        assert_eq!(text_width("", 70).unwrap(), 0.0);
    }

    #[test]
    fn text_width_rejects_non_ascii_and_nonpositive_height() {
        assert!(text_width("ARCADE ✓", 24).is_err());
        assert!(text_width("ARCADE", 0).is_err());
    }

    #[test]
    fn required_arcade_glyphs_have_shapes_and_space_is_blank() {
        for character in "ABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789:/-.+<>!".chars() {
            assert!(glyph_rows(character).iter().any(|row| *row != 0));
        }
        assert_eq!(glyph_rows(' '), [0; 7]);
    }

    #[test]
    fn virtual_canvas_scales_to_fit_and_anchors_its_origin_at_center() {
        assert_eq!(viewport_scale([1920, 720]).unwrap(), 1.0);
        assert_eq!(viewport_scale([1280, 1024]).unwrap(), 1.0);
        assert_eq!(viewport_scale([2560, 1440]).unwrap(), 2.0);
        let origin = widget_transform(0.0, 0.0, 1.0, 1.0).anchored_position;
        assert_eq!(origin, Vec2::new(-640.0, 360.0));
    }

    #[test]
    fn arcade_text_mesh_is_a_sequence_of_contiguous_retained_ui_quads() {
        let widget = Widget {
            text: "ARCADE: 42/3+<>!".into(),
            x: 20,
            y: 12,
            scale: 35,
            rgb: 0x42d9ff,
            align: 0,
        };
        let (_, geometry, count) = widget_geometry(&widget, MAX_OVERLAY_QUADS)
            .unwrap()
            .unwrap();
        let quads = geometry.quads();
        assert_eq!(quads.quads.len(), count);
        assert!(quads.triangles.is_empty());
    }

    #[test]
    fn arcade_text_uses_contiguous_cell_runs_and_preserves_srgb_tint() {
        let widget = Widget {
            text: "A".into(),
            x: 0,
            y: 0,
            scale: 14,
            rgb: 0x804020,
            align: 0,
        };
        let (_, geometry, _) = widget_geometry(&widget, MAX_OVERLAY_QUADS)
            .unwrap()
            .unwrap();
        let first = geometry.quads().quads[0];
        assert_eq!(
            first.positions,
            [
                [2.0, -2.0, 0.0],
                [8.0, -2.0, 0.0],
                [8.0, 0.0, 0.0],
                [2.0, 0.0, 0.0]
            ]
        );
        assert_eq!(
            first.color,
            [128.0 / 255.0, 64.0 / 255.0, 32.0 / 255.0, 1.0]
        );
    }

    #[test]
    fn whitespace_only_text_requires_a_positive_height() {
        let widget = Widget {
            text: " ".into(),
            x: 0,
            y: 0,
            scale: 0,
            rgb: 0xffffff,
            align: 0,
        };
        assert!(widget_geometry(&widget, MAX_OVERLAY_QUADS).is_err());
    }

    #[test]
    fn screen_space_overlay_builds_for_reference_and_wide_viewports() {
        let widgets = [
            Widget {
                text: String::new(),
                x: 40,
                y: 32,
                scale: 180,
                rgb: 0x102030,
                align: 48,
            },
            Widget {
                text: "SCORE: 07".into(),
                x: 640,
                y: 24,
                scale: 28,
                rgb: 0xffffff,
                align: 1,
            },
        ];
        let expected = 1 + glyph_run_count(&widgets[1].text).unwrap();
        for viewport in [[1280, 720], [1920, 720], [1280, 1024]] {
            let overlay = build_overlay(&widgets, viewport).unwrap();
            assert_eq!(overlay.quad_count(), expected);
        }
    }
}
