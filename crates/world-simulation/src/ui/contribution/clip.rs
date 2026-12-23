use crate::ui::{RectLayout, UiLayout};
use crate::{ComponentDesc, ObjectHandle, World};
use glam::Vec2;
use std::collections::BTreeMap;

/// The first renderer clip, including an explicit no-clip value, for each object.
#[derive(Clone)]
pub(in crate::ui) struct CanvasClips(BTreeMap<ObjectHandle, Option<[f32; 4]>>);

impl CanvasClips {
    pub(in crate::ui) fn from_components<'a>(
        components: impl Iterator<Item = &'a crate::ComponentSnapshot>,
    ) -> Self {
        let mut clips = BTreeMap::new();
        for component in components {
            if let ComponentDesc::CanvasRenderer(renderer) = &component.desc {
                clips.entry(component.object).or_insert(renderer.clip_rect);
            }
        }
        Self(clips)
    }

    fn get(&self, object: ObjectHandle) -> Option<[f32; 4]> {
        self.0.get(&object).copied().flatten()
    }

    /// Takes the clip of `object` from its own components alone.
    fn refresh_object<'a>(
        &mut self,
        object: ObjectHandle,
        components: impl Iterator<Item = &'a crate::ComponentSnapshot>,
    ) {
        self.0.remove(&object);
        self.0.extend(Self::from_components(components).0);
    }
}

/// Shared clip lookup and root-canvas map for one UI extraction.
#[derive(Clone)]
pub(in crate::ui) struct ClipContext {
    clips: CanvasClips,
    roots: BTreeMap<ObjectHandle, ObjectHandle>,
}

impl ClipContext {
    pub(in crate::ui) fn new(world: &World) -> Self {
        Self {
            clips: CanvasClips::from_components(world.published_components()),
            roots: super::super::graphics::root_canvases(world),
        }
    }

    pub(in crate::ui) fn from_parts<'a>(
        components: impl Iterator<Item = &'a crate::ComponentSnapshot>,
        roots: BTreeMap<ObjectHandle, ObjectHandle>,
    ) -> Self {
        Self {
            clips: CanvasClips::from_components(components),
            roots,
        }
    }

    /// Takes the clip of `object` from its own published components, leaving every other clip.
    pub(in crate::ui) fn refresh_object<'a>(
        &mut self,
        object: ObjectHandle,
        components: impl Iterator<Item = &'a crate::ComponentSnapshot>,
    ) {
        self.clips.refresh_object(object, components);
    }

    /// Root canvas of each canvas, built once for the extraction.
    pub(in crate::ui) fn roots(&self) -> &BTreeMap<ObjectHandle, ObjectHandle> {
        &self.roots
    }
}

/// Lower-left pixel clip bounds, intersected with the canvas viewport and rounded inward.
pub(in crate::ui) fn screen_clip(
    layout: &UiLayout,
    rect: &RectLayout,
    context: &ClipContext,
) -> [u32; 4] {
    screen_clip_with(layout.viewport, rect, context, |object| layout.rect(object))
}

pub(in crate::ui) fn screen_clip_with<'a>(
    viewport: glam::UVec2,
    rect: &RectLayout,
    context: &ClipContext,
    lookup: impl FnOnce(ObjectHandle) -> Option<&'a RectLayout>,
) -> [u32; 4] {
    let viewport = viewport.as_vec2();
    let mut low = Vec2::ZERO;
    let mut high = viewport;
    let clip = context.clips.get(rect.object);
    if let Some([x, y, width, height]) = clip.filter(|c| c.iter().all(|v| v.is_finite()))
        && let Some(canvas) = context
            .roots
            .get(&rect.canvas)
            .and_then(|&root| lookup(root))
    {
        let min = canvas.drawn_point(glam::Vec3::new(x, y, 0.)).truncate();
        let max = canvas
            .drawn_point(glam::Vec3::new(x + width, y + height, 0.))
            .truncate();
        low = low.max(min).min(viewport).ceil();
        high = high.min(max).max(low).floor();
    }
    if let Some([min, max]) = rect.clip_bounds {
        low = low.max(min).min(viewport).ceil();
        high = high.min(max).floor().max(low);
    }
    let low = low.as_uvec2();
    let high = high.as_uvec2();
    [low.x, low.y, high.x - low.x, high.y - low.y]
}

/// Text also clips to its own rectangle. Local glyph clipping handles affine edges;
/// this scissor intersects the inherited screen-space viewport.
pub(in crate::ui) fn text_clip(clip: [u32; 4], rect: &RectLayout) -> [u32; 4] {
    let Some(corners) = rect.screen_corners else {
        return clip;
    };
    let low = corners.into_iter().fold(Vec2::INFINITY, Vec2::min).ceil();
    let high = corners
        .into_iter()
        .fold(Vec2::NEG_INFINITY, Vec2::max)
        .floor();
    let [x, y, width, height] = clip;
    let min = glam::UVec2::new(x, y).as_vec2();
    let max = glam::UVec2::new(x + width, y + height).as_vec2();
    let low = low.max(min).min(max).as_uvec2();
    let high = high.min(max).max(low.as_vec2()).as_uvec2();
    [low.x, low.y, high.x - low.x, high.y - low.y]
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{ObjectDesc, World, WorldSettings};

    #[test]
    fn clip_index_keeps_first_renderer_per_object_and_walks_input_once() {
        let mut world = World::new(WorldSettings::default()).unwrap();
        let clipped = world.create_object(ObjectDesc::default()).unwrap();
        let unclipped = world.create_object(ObjectDesc::default()).unwrap();
        world
            .add_component(
                clipped,
                ComponentDesc::CanvasRenderer(crate::ui::CanvasRenderer {
                    clip_rect: Some([1., 2., 3., 4.]),
                    ..Default::default()
                }),
            )
            .unwrap();
        world
            .add_component(
                unclipped,
                ComponentDesc::CanvasRenderer(crate::ui::CanvasRenderer::default()),
            )
            .unwrap();
        let mut components: Vec<_> = world.published_components().cloned().collect();
        let first = components
            .iter()
            .position(|component| {
                component.object == clipped
                    && matches!(component.desc, ComponentDesc::CanvasRenderer(_))
            })
            .unwrap();
        let mut duplicate = components[first].clone();
        let ComponentDesc::CanvasRenderer(renderer) = &mut duplicate.desc else {
            panic!("first component is the clipped renderer");
        };
        renderer.clip_rect = Some([9., 9., 9., 9.]);
        components.insert(first + 1, duplicate);
        let expected_visits = components.len();

        let mut visits = 0;
        let clips = CanvasClips::from_components(components.iter().inspect(|_| visits += 1));

        assert_eq!(visits, expected_visits);
        assert_eq!(clips.get(clipped), Some([1., 2., 3., 4.]));
        assert_eq!(clips.get(unclipped), None);
    }
}
