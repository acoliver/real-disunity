//! Membership and placement of `CanvasRenderer` triangles in authored camera lists.
use std::collections::BTreeMap;
use std::sync::Arc;

use glam::{Mat4, Vec3};
use rustc_hash::FxHashMap;

use self::order::renderer_hierarchy_order;
use super::layout::UiPlacement;
use super::tint::{channel, unit};
use super::{Canvas, CanvasMode, CanvasRenderer, RectTransform, UiTexture};
use crate::graphics::{
    GeneratedColour, MAIN_TEXTURE, PropertyValue, RendererMesh, RendererView, ShaderProperties,
    TextureRef, TextureSlot,
};
use crate::shadows::CASTS_NO_SHADOW;
use crate::{ComponentSnapshot, ObjectHandle, World, WorldError};

/// The renderer's own alpha as drawn, from 0 to 1. The stored values stay as authored.
pub(crate) fn alpha(renderer: &CanvasRenderer) -> f32 {
    unit(renderer.alpha) * unit(renderer.color[3])
}

pub(crate) fn has_triangles(renderer: &CanvasRenderer) -> bool {
    renderer
        .geometry
        .as_ref()
        .is_some_and(|mesh| !mesh.indices().is_empty())
}

mod order;

#[derive(Clone, Copy)]
struct Node {
    /// The `ui_parts_epoch` this node was read at. A cached node older than the world's epoch
    /// is read again, so an edit that changes what the node reads is never answered from cache.
    parts_epoch: u64,
    rect: Option<RectTransform>,
    root: Option<(ObjectHandle, CanvasMode)>,
    sorting: (i32, i32),
    sort_canvas: Option<ObjectHandle>,
    enabled: bool,
    alpha: f32,
}

/// One ancestry cache per set walk or snapshot take. Membership never resolves placement.
#[derive(Clone, Default)]
pub(crate) struct WorldGraphics {
    nodes: FxHashMap<ObjectHandle, Node>,
    placements: FxHashMap<ObjectHandle, UiPlacement>,
    chain: Vec<ObjectHandle>,
}

impl WorldGraphics {
    fn node(&mut self, world: &World, object: ObjectHandle) -> Result<Node, WorldError> {
        let epoch = world.ui_epoch();
        let mut parent = uncached_chain(world, &self.nodes, &mut self.chain, object, epoch)?;
        for &at in self.chain.iter().rev() {
            let node = read_node(world, at, parent, epoch)?;
            self.nodes.insert(at, node);
            parent = Some(node);
        }
        Ok(parent.expect("chain contains the requested node"))
    }

    fn placement(&mut self, world: &World, object: ObjectHandle) -> Result<Mat4, WorldError> {
        let epoch = world.ui_epoch();
        let mut parent = uncached_chain(world, &self.placements, &mut self.chain, object, epoch)?;
        for &at in self.chain.iter().rev() {
            let placed = world
                .ui_placement(at, self.nodes[&at].rect.as_ref(), parent)?
                .validate()?;
            self.placements.insert(at, placed);
            parent = Some(placed);
        }
        Ok(parent
            .expect("chain contains the requested placement")
            .matrix)
    }

    /// Use anchored placement for descendants of a world canvas without applying its draw rules.
    pub(crate) fn anchored_world_matrix(
        &mut self,
        world: &World,
        object: ObjectHandle,
    ) -> Result<Option<Mat4>, WorldError> {
        let node = self.node(world, object)?;
        if matches!(node.root, Some((_, CanvasMode::WorldSpace))) {
            return self.placement(world, object).map(Some);
        }
        Ok(None)
    }

    pub(crate) fn admits(
        &mut self,
        world: &World,
        object: ObjectHandle,
        renderer: &CanvasRenderer,
    ) -> bool {
        self.node(world, object).is_ok_and(|node| {
            node.world_root().is_some() && node.enabled && alpha(renderer) * unit(node.alpha) > 0.
        })
    }

    pub(crate) fn ordered(
        world: &World,
        mut leaves: Vec<(ObjectHandle, crate::ComponentHandle)>,
    ) -> impl Iterator<Item = crate::ComponentHandle> {
        if leaves.len() > 1 {
            let order = renderer_hierarchy_order(world, leaves.iter().map(|&(owner, _)| owner))
                .unwrap_or_default();
            leaves.sort_by_key(|(owner, _)| order.get(owner).copied().unwrap_or(usize::MAX));
        }
        leaves.into_iter().map(|(_, handle)| handle)
    }

    /// The set fixes eligibility. Read the surviving payload and placement even if it is now hidden.
    /// Returns the object of the leaf's outermost sorting group too, for the caller to place.
    pub(crate) fn view(
        &mut self,
        world: &World,
        component: &ComponentSnapshot,
        renderer: &CanvasRenderer,
    ) -> Result<Option<(RendererView, Option<ObjectHandle>)>, WorldError> {
        if world.lifetime.components.contains(&component.handle) || !has_triangles(renderer) {
            return Ok(None);
        }
        let object = component.object;
        let node = self.node(world, object)?;
        let Some(root) = node.world_root() else {
            return Ok(None);
        };
        let leaf_matrix = self.placement(world, object)?;
        let clip = renderer
            .clip_rect
            .map(|rect| {
                let root_matrix = self.placements[&root].matrix;
                local_clip(leaf_matrix.inverse() * root_matrix, rect)
                    .ok_or(super::UiError::UnsupportedWorldClip)
            })
            .transpose()?;
        let property_block = draw_properties(clip, renderer.authored_texture)?;
        let tint = view_tint(renderer, node.alpha);
        let Some(geometry) = renderer.geometry.as_ref() else {
            return Ok(None);
        };
        let geometry = Arc::clone(geometry);
        let (sort_key, holder) = world.grouped_sort_key(object, node.sorting.0, node.sorting.1)?;
        let view = RendererView {
            component: component.handle,
            local_to_world: leaf_matrix.to_cols_array(),
            mesh: RendererMesh::Generated {
                component: component.handle,
                geometry,
                tint,
                colour: GeneratedColour::CanvasGamma,
                sort_origin: self.placements[&node.sort_canvas.unwrap_or(root)]
                    .matrix
                    .w_axis
                    .truncate()
                    .to_array(),
            },
            layer: u32::from(world.object_layer(object)?),
            rendering_layer_mask: 1,
            shadow_casting_mode: CASTS_NO_SHADOW,
            materials: vec![world_material(world, renderer)],
            render_queue: None,
            sorting_layer: node.sorting.0,
            sorting_order: node.sorting.1,
            sorting_fudge: 0.0,
            sort_key,
            group_origin: None,
            property_block,
            slot_blocks: BTreeMap::new(),
        };
        Ok(Some((view, holder)))
    }
}

fn world_material(world: &World, renderer: &CanvasRenderer) -> Option<crate::graphics::MaterialId> {
    renderer
        .world_material
        .filter(|id| world.material(*id).is_ok())
}

fn view_tint(renderer: &CanvasRenderer, group_alpha: f32) -> [f32; 4] {
    let [r, g, b, _] = renderer.color;
    [
        channel(r),
        channel(g),
        channel(b),
        alpha(renderer) * unit(group_alpha),
    ]
}

fn draw_properties(
    clip: Option<[f32; 4]>,
    texture: Option<UiTexture>,
) -> Result<Option<ShaderProperties>, WorldError> {
    let texture = match texture {
        Some(UiTexture::Image(id)) => Some(TextureRef::Asset(id)),
        Some(UiTexture::Target(id)) => Some(TextureRef::Render(id)),
        Some(UiTexture::Coverage(_)) => return Err(super::UiError::InvalidCanvasRenderer.into()),
        None => None,
    };
    if clip.is_none() && texture.is_none() {
        return Ok(None);
    }
    let mut block = ShaderProperties::default();
    if let Some(clip) = clip {
        block.set(PropertyValue::Vector("_ClipRect".into(), clip))?;
    }
    if let Some(texture) = texture {
        block.set(PropertyValue::Texture(
            MAIN_TEXTURE.into(),
            TextureSlot {
                texture,
                ..TextureSlot::default()
            },
        ))?;
    }
    Ok(Some(block))
}

impl Node {
    fn world_root(self) -> Option<ObjectHandle> {
        match (self.rect, self.root) {
            (Some(_), Some((root, CanvasMode::WorldSpace))) => Some(root),
            _ => None,
        }
    }
}

#[cfg(test)]
thread_local! {
    /// How many ancestry nodes were read from the world.
    pub(crate) static NODE_READS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

fn read_node(
    world: &World,
    object: ObjectHandle,
    parent: Option<Node>,
    parts_epoch: u64,
) -> Result<Node, WorldError> {
    #[cfg(test)]
    NODE_READS.with(|reads| reads.set(reads.get() + 1));
    let parts = world.ui_parts_at(object)?;
    let rect = parts.rect;
    let canvas = parts.canvas;
    let group = parts.group;
    let outer = parent.and_then(|p| p.root);
    let parent_alpha = parent.map_or(1., |p| p.alpha);
    let own_sorting = canvas.filter(|c| outer.is_none() || (c.enabled && c.override_sorting));
    Ok(Node {
        parts_epoch,
        rect,
        root: outer.or_else(|| canvas.map(|c| (object, c.mode))),
        sorting: own_sorting.map_or_else(|| parent.map_or((0, 0), |p| p.sorting), sorting),
        sort_canvas: own_sorting
            .map(|_| object)
            .or_else(|| parent.and_then(|p| p.sort_canvas)),
        enabled: world.live_object(object)?.active
            && parent.is_none_or(|p| p.enabled)
            && canvas.is_none_or(|c| c.enabled && rect.is_some()),
        alpha: group.map_or(parent_alpha, |g| {
            g.alpha
                * if g.inherits_parent_alpha() {
                    parent_alpha
                } else {
                    1.
                }
        }),
    })
}

fn sorting(canvas: Canvas) -> (i32, i32) {
    (canvas.sorting_layer, canvas.sorting_order)
}

/// Collect the missing tail and return the first cached ancestor, if any.
fn uncached_chain<T: Cached + Copy>(
    world: &World,
    cached: &FxHashMap<ObjectHandle, T>,
    chain: &mut Vec<ObjectHandle>,
    object: ObjectHandle,
    parts_epoch: u64,
) -> Result<Option<T>, WorldError> {
    chain.clear();
    let mut current = Some(object);
    while let Some(at) = current {
        if let Some(value) = cached.get(&at)
            && value.cached_at() >= parts_epoch
        {
            return Ok(Some(*value));
        }
        chain.push(at);
        current = world.parent(at)?;
    }
    Ok(None)
}

/// A cached entry the ancestry walk can reuse, which answers the epoch it was read at.
trait Cached {
    fn cached_at(&self) -> u64;
}

impl Cached for Node {
    fn cached_at(&self) -> u64 {
        self.parts_epoch
    }
}

impl Cached for UiPlacement {
    fn cached_at(&self) -> u64 {
        self.parts_epoch
    }
}

fn local_clip(relative: Mat4, [x, y, width, height]: [f32; 4]) -> Option<[f32; 4]> {
    const EPSILON: f32 = 1e-5;
    if !relative.is_finite() || relative.determinant() == 0. {
        return None;
    }
    let across = relative.x_axis.truncate().normalize();
    let up = relative.y_axis.truncate().normalize();
    let axis = |direction: Vec3, expected: Vec3| direction.abs().abs_diff_eq(expected, EPSILON);
    if !((axis(across, Vec3::X) && axis(up, Vec3::Y))
        || (axis(across, Vec3::Y) && axis(up, Vec3::X)))
    {
        return None;
    }
    let a = relative.transform_point3(Vec3::new(x, y, 0.)).truncate();
    let b = relative
        .transform_point3(Vec3::new(x + width, y + height, 0.))
        .truncate();
    (a.is_finite() && b.is_finite()).then(|| {
        let min = a.min(b);
        let max = a.max(b);
        [min.x, min.y, max.x, max.y]
    })
}

#[cfg(test)]
mod tests;
