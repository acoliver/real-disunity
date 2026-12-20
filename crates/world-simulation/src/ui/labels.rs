use crate::{ComponentDesc, ObjectHandle, World, WorldError};
use glam::Vec2;

use super::{UiLayoutRules, contribution::text_admission, group::groups_by_object};
use crate::presentation::extraction::ScreenCamera;

#[derive(Clone, Debug, PartialEq)]
pub struct UiLabel {
    pub object: ObjectHandle,
    pub text: String,
    pub screen_rect: [f32; 4],
    pub visible: bool,
}

pub(super) fn labels(world: &World, viewport: [u32; 2]) -> Result<Vec<UiLabel>, WorldError> {
    let layout = world.ui_layout(viewport.into(), &UiLayoutRules::default())?;
    let groups = groups_by_object(world.published_components());
    let screen = ScreenCamera::new(world);
    let camera = screen.selected()?.map(|selected| selected.camera);
    let mut labels = Vec::new();
    for component in world.published_components() {
        let ComponentDesc::Text(run) = &component.desc else {
            continue;
        };
        let rect = layout.rect(component.object);
        let alpha = rect
            .map(|rect| text_admission(world, component.object, rect, &groups, camera))
            .transpose()?
            .flatten();
        let admitted = rect.is_some_and(|rect| rect.on_screen() && alpha.is_some());
        let screen_rect = rect.map_or([0.; 4], |rect| screen_rect(rect, viewport[1] as f32));
        let clipped = rect.is_some_and(|rect| {
            let [x, y, width, height] = screen_rect;
            let bounds = rect.clip_bounds.map_or(
                [
                    Vec2::ZERO,
                    Vec2::new(viewport[0] as f32, viewport[1] as f32),
                ],
                |bounds| {
                    [
                        Vec2::new(bounds[0].x, viewport[1] as f32 - bounds[1].y),
                        Vec2::new(bounds[1].x, viewport[1] as f32 - bounds[0].y),
                    ]
                },
            );
            width > 0.
                && height > 0.
                && x < bounds[1].x
                && x + width > bounds[0].x
                && y < bounds[1].y
                && y + height > bounds[0].y
        });
        labels.push(UiLabel {
            object: component.object,
            text: run.text.clone(),
            screen_rect,
            visible: run.enabled && admitted && alpha.is_some() && clipped,
        });
    }
    Ok(labels)
}

fn screen_rect(rect: &super::RectLayout, viewport_height: f32) -> [f32; 4] {
    let Some(corners) = rect.screen_corners else {
        return [0.; 4];
    };
    let left = corners
        .iter()
        .map(|point| point.x)
        .fold(f32::INFINITY, f32::min);
    let right = corners
        .iter()
        .map(|point| point.x)
        .fold(f32::NEG_INFINITY, f32::max);
    let bottom = corners
        .iter()
        .map(|point| point.y)
        .fold(f32::INFINITY, f32::min);
    let top = corners
        .iter()
        .map(|point| point.y)
        .fold(f32::NEG_INFINITY, f32::max);
    [left, viewport_height - top, right - left, top - bottom]
}
