use std::sync::Arc;

use glam::{IVec2, UVec2, Vec2};
use worldrunner_render_scene::simulation::UiOverlay;
use worldrunner_world_simulation::{
    ComponentDesc, ObjectDesc, ObjectHandle, ParentSpace, World, WorldSettings,
    ui::{
        Canvas, CanvasMode, CanvasRenderer, CanvasScale, RectTransform, UiExtraUv, UiGeometry,
        UiLayoutRules, UiLimits, UiVertex, contribution::extract_ui_layout,
    },
};

use crate::{RetainedHost, RetainedUpdate};

const MAX_OVERLAY_QUADS: usize = 10_000;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Quad {
    pub rect: [f32; 4],
    pub rgb: u32,
}

pub fn show(host: &mut RetainedHost, widgets: &[Quad], canvas: [i32; 2]) -> Result<(), String> {
    validate_quads(widgets)?;
    let overlay = build_overlay(widgets, host.size(), canvas)?;
    host.apply(RetainedUpdate::Ui(Arc::new(overlay)))
        .map_err(|error| error.to_string())
}

fn build_overlay(
    widgets: &[Quad],
    viewport: [u32; 2],
    canvas: [i32; 2],
) -> Result<UiOverlay, String> {
    let scale = viewport_scale(viewport, canvas)?;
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

    if !widgets.is_empty() {
        let geometry = Arc::new(batch_geometry(widgets, canvas)?);
        add_batch(&mut world, root, geometry, canvas)?;
    }

    let layout = world
        .ui_layout(UVec2::from_array(viewport), &UiLayoutRules::default())
        .map_err(|error| error.to_string())?;
    let fonts = worldrunner_world_simulation::ui::FontBook::new(UiLimits::default())
        .map_err(|error| error.to_string())?;
    let plan = extract_ui_layout(&world, &fonts, layout).map_err(|error| error.to_string())?;
    UiOverlay::new(plan).map_err(|error| error.to_string())
}

fn add_batch(
    world: &mut World,
    root: ObjectHandle,
    geometry: Arc<UiGeometry>,
    canvas: [i32; 2],
) -> Result<(), String> {
    let object = world
        .create_object(ObjectDesc::default())
        .map_err(|error| error.to_string())?;
    world
        .add_component(
            object,
            ComponentDesc::RectTransform(RectTransform {
                anchor_min: Vec2::splat(0.5),
                anchor_max: Vec2::splat(0.5),
                pivot: Vec2::splat(0.5),
                size_delta: IVec2::from_array(canvas).as_vec2(),
                ..RectTransform::default()
            }),
        )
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
        .map(|_| ())
        .map_err(|error| error.to_string())
}

fn viewport_scale(viewport: [u32; 2], canvas: [i32; 2]) -> Result<f32, String> {
    if viewport.contains(&0) || viewport.iter().any(|dimension| *dimension > 16_384) {
        return Err("UI viewport dimensions must be within 1..=16384".into());
    }
    if canvas
        .iter()
        .any(|dimension| !(1..=16_384).contains(dimension))
    {
        return Err("UI canvas dimensions must be within 1..=16384".into());
    }
    Ok((UVec2::from_array(viewport).as_vec2() / IVec2::from_array(canvas).as_vec2()).min_element())
}

fn validate_quads(quads: &[Quad]) -> Result<(), String> {
    if quads.len() > MAX_OVERLAY_QUADS {
        return Err(format!(
            "UI frame exceeds the {MAX_OVERLAY_QUADS}-quad safety limit"
        ));
    }
    for quad in quads {
        let [x, y, width, height] = quad.rect;
        if !quad.rect.iter().all(|value| value.is_finite())
            || !(x + width).is_finite()
            || !(y + height).is_finite()
        {
            return Err("quad coordinates and extents must be finite".into());
        }
        if width <= 0.0 || height <= 0.0 {
            return Err("quad width and height must be positive".into());
        }
        if quad.rgb > 0x00ff_ffff {
            return Err("quad color must be an sRGB 0xRRGGBB value".into());
        }
    }
    Ok(())
}

fn batch_geometry(quads: &[Quad], canvas: [i32; 2]) -> Result<UiGeometry, String> {
    let mut vertices = Vec::with_capacity(quads.len() * 4);
    let mut indices = Vec::with_capacity(quads.len() * 6);
    let [half_width, half_height] = (IVec2::from_array(canvas).as_vec2() * 0.5).to_array();
    for quad in quads {
        let [x, y, width, height] = quad.rect;
        let points = [
            [x - half_width, half_height - y - height],
            [x - half_width + width, half_height - y - height],
            [x - half_width + width, half_height - y],
            [x - half_width, half_height - y],
        ];
        append_quad(&mut vertices, &mut indices, points, srgb_color(quad.rgb))?;
    }
    UiGeometry::new(vertices, indices).map_err(|error| error.to_string())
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

fn srgb_color(rgb: u32) -> [f32; 4] {
    let [_, r, g, b] = rgb.to_be_bytes();
    [r, g, b, 255].map(|x| f32::from(x) / 255.0)
}

#[cfg(test)]
mod tests {
    use super::{MAX_OVERLAY_QUADS, Quad, batch_geometry, validate_quads};

    #[test]
    fn quads_batch_into_one_geometry_with_logical_positions_and_srgb_tints() {
        let quads = [
            Quad {
                rect: [10.0, 20.0, 30.0, 40.0],
                rgb: 0x804020,
            },
            Quad {
                rect: [50.0, 60.0, 5.0, 6.0],
                rgb: 0x42d9ff,
            },
        ];
        validate_quads(&quads).unwrap();
        let geometry = batch_geometry(&quads, [1280, 720]).unwrap();
        let rendered = geometry.quads();
        assert_eq!(rendered.quads.len(), 2);
        assert!(rendered.triangles.is_empty());
        assert_eq!(
            rendered.quads[0].positions,
            [
                [-630.0, 300.0, 0.0],
                [-600.0, 300.0, 0.0],
                [-600.0, 340.0, 0.0],
                [-630.0, 340.0, 0.0]
            ]
        );
        assert_eq!(
            rendered.quads[0].color,
            [128.0 / 255.0, 64.0 / 255.0, 32.0 / 255.0, 1.0]
        );
        assert_eq!(
            rendered.quads[1].color,
            [66.0 / 255.0, 217.0 / 255.0, 1.0, 1.0]
        );
    }

    #[test]
    fn quad_validation_rejects_bad_geometry_colors_and_batches_over_the_limit() {
        assert!(
            validate_quads(&[Quad {
                rect: [0.0, 0.0, 0.0, 1.0],
                rgb: 0,
            }])
            .is_err()
        );
        assert!(
            validate_quads(&[Quad {
                rect: [f32::NAN, 0.0, 1.0, 1.0],
                rgb: 0,
            }])
            .is_err()
        );
        assert!(
            validate_quads(&[Quad {
                rect: [0.0, 0.0, 1.0, 1.0],
                rgb: 0x0100_0000,
            }])
            .is_err()
        );
        let too_many = vec![
            Quad {
                rect: [0.0, 0.0, 1.0, 1.0],
                rgb: 0,
            };
            MAX_OVERLAY_QUADS + 1
        ];
        assert!(validate_quads(&too_many).is_err());
    }
}
