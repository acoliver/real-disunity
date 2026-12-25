//! The sprite and tilemap quads of a frame, in component order.
use std::collections::BTreeMap;
use std::sync::Mutex;

use glam::Mat4;
use rustc_hash::FxHashMap;

use super::dirty_owners::{dirty_owners, owner_components};
use super::extraction::{SpriteQuad, extract_sprite, quad, view_basis};
use super::lighting::GlobalLighting;
use crate::presentation_revisions::PresentationChange;
use crate::world::ComponentSnapshot;
use crate::{
    ComponentDesc, ComponentHandle, ObjectHandle, PresentationChanges, PresentationCursor,
    PresentationKinds, World, WorldError,
};

/// Every quad the published sprites and tilemaps draw, tinted by `lighting` and culled by the
/// camera `mask`, in component order. The result is not sorted for drawing.
///
/// The committed world keeps its quads per component between calls and reads again only the
/// owners the presentation changes name. A staged edit has no committed events and an
/// interpolated pose moves with the clock alone, so neither can use or fill the cache.
pub(super) fn extract_sprite_quads(
    world: &World,
    mask: u32,
    lighting: &GlobalLighting,
) -> Result<Vec<SpriteQuad>, WorldError> {
    let reader = QuadReader {
        world,
        mask,
        lighting,
    };
    if world.staging.is_some() || world.has_step_poses() {
        return reader.read_all();
    }
    let quads = world.sprite_quads.extract(&reader)?;
    #[cfg(any(test, all(debug_assertions, feature = "verify-mesh-extraction")))]
    if verify_quads() {
        assert_eq!(
            quads,
            reader.read_all()?,
            "incremental sprite extraction diverged"
        );
    }
    Ok(quads)
}

#[cfg(any(test, all(debug_assertions, feature = "verify-mesh-extraction")))]
fn verify_quads() -> bool {
    #[cfg(test)]
    if READS.get().is_some() {
        return false;
    }
    true
}

struct QuadReader<'a> {
    world: &'a World,
    mask: u32,
    lighting: &'a GlobalLighting,
}

impl QuadReader<'_> {
    fn read_all(&self) -> Result<Vec<SpriteQuad>, WorldError> {
        let mut quads = Vec::new();
        for component in self.world.published_components() {
            quads.extend(self.component(component)?);
        }
        Ok(quads)
    }

    /// The quads of one component: none unless it is an enabled sprite or tilemap on an active
    /// object whose layer the camera mask admits.
    fn component(&self, component: &ComponentSnapshot) -> Result<Vec<SpriteQuad>, WorldError> {
        if !matches!(
            component.desc,
            ComponentDesc::Sprite(_) | ComponentDesc::Tilemap(_)
        ) {
            return Ok(Vec::new());
        }
        #[cfg(test)]
        if let Some(count) = READS.get() {
            READS.set(Some(count + 1));
        }
        let world = self.world;
        if !world.active_in_hierarchy(component.object)? {
            return Ok(Vec::new());
        }
        let presented = world.presented_matrix(component.object)?;
        match &component.desc {
            ComponentDesc::Sprite(renderer) if renderer.enabled && self.admits(component)? => {
                let mut renderer = renderer.clone();
                renderer.color = self.lighting.color(&renderer);
                let Some(mut quad) = extract_sprite(&renderer, presented) else {
                    return Ok(Vec::new());
                };
                quad.lighting = renderer.lighting;
                quad.sort_key = world.draw_sort_key(
                    component.object,
                    renderer.sorting_layer,
                    renderer.sorting_order,
                )?;
                Ok(vec![quad])
            }
            ComponentDesc::Tilemap(map) if map.enabled && self.admits(component)? => {
                let key =
                    world.draw_sort_key(component.object, map.sorting_layer, map.sorting_order)?;
                let mut quads = Vec::new();
                append_tiles(
                    &mut quads,
                    map,
                    view_basis() * presented,
                    self.lighting,
                    &key,
                );
                Ok(quads)
            }
            _ => Ok(Vec::new()),
        }
    }

    fn admits(&self, component: &ComponentSnapshot) -> Result<bool, WorldError> {
        let layer = self.world.object_layer(component.object)?;
        Ok(self.mask & 1u32.checked_shl(u32::from(layer)).unwrap_or(0) != 0)
    }
}

/// Observation of committed world state, shared by callers of the immutable extraction API.
#[derive(Default)]
pub(crate) struct SpriteQuadCache(Mutex<Option<CachedQuads>>);

#[cfg(test)]
impl Clone for SpriteQuadCache {
    fn clone(&self) -> Self {
        Self::default()
    }
}

struct CachedQuads {
    cursor: PresentationCursor,
    mask: u32,
    lighting: GlobalLighting,
    // Component handles sort by arena slot within a world, including after slot reuse.
    quads: BTreeMap<ComponentHandle, Vec<SpriteQuad>>,
    owners: FxHashMap<ObjectHandle, Vec<ComponentHandle>>,
}

type OwnerQuads = Vec<(ComponentHandle, Vec<SpriteQuad>)>;

impl SpriteQuadCache {
    fn extract(&self, reader: &QuadReader<'_>) -> Result<Vec<SpriteQuad>, WorldError> {
        let mut cache = self.0.lock().expect("sprite quad cache lock poisoned");
        if let Some(cached) = cache.as_mut()
            && cached.mask == reader.mask
            && cached.lighting == *reader.lighting
            && let PresentationChanges::Changes { cursor, changes } = reader
                .world
                .changes_since(cached.cursor, PresentationKinds::ALL)
            && cached.refresh(reader, cursor, &changes).is_ok()
        {
            return Ok(cached.output());
        }
        // A failed delta is also read in full component order so errors retain their precedence.
        let rebuilt = CachedQuads::rebuild(reader)?;
        let output = rebuilt.output();
        *cache = Some(rebuilt);
        Ok(output)
    }
}

impl CachedQuads {
    fn rebuild(reader: &QuadReader<'_>) -> Result<Self, WorldError> {
        let world = reader.world;
        let mut by_owner: BTreeMap<ObjectHandle, OwnerQuads> = BTreeMap::new();
        for component in world.published_components() {
            let quads = reader.component(component)?;
            if !quads.is_empty() {
                by_owner
                    .entry(component.object)
                    .or_default()
                    .push((component.handle, quads));
            }
        }
        let mut cached = Self {
            cursor: PresentationCursor(world.next_presentation_change),
            mask: reader.mask,
            lighting: reader.lighting.clone(),
            quads: BTreeMap::new(),
            owners: FxHashMap::default(),
        };
        cached.apply(by_owner);
        Ok(cached)
    }

    fn refresh(
        &mut self,
        reader: &QuadReader<'_>,
        cursor: PresentationCursor,
        changes: &[PresentationChange],
    ) -> Result<(), WorldError> {
        let mut updates = BTreeMap::new();
        for owner in dirty_owners(reader.world, changes, |_| None) {
            let mut quads = OwnerQuads::new();
            for component in owner_components(reader.world, owner) {
                let read = reader.component(component)?;
                if !read.is_empty() {
                    quads.push((component.handle, read));
                }
            }
            updates.insert(owner, quads);
        }
        self.apply(updates);
        self.cursor = cursor;
        Ok(())
    }

    fn apply(&mut self, updates: BTreeMap<ObjectHandle, OwnerQuads>) {
        // Remove the entire dirty set first: a retired slot can be reused by another owner.
        for owner in updates.keys() {
            for handle in self.owners.remove(owner).unwrap_or_default() {
                self.quads.remove(&handle);
            }
        }
        for (owner, quads) in updates {
            if quads.is_empty() {
                continue;
            }
            self.owners
                .insert(owner, quads.iter().map(|(handle, _)| *handle).collect());
            self.quads.extend(quads);
        }
    }

    fn output(&self) -> Vec<SpriteQuad> {
        self.quads.values().flatten().cloned().collect()
    }
}

fn append_tiles(
    quads: &mut Vec<SpriteQuad>,
    map: &crate::tilemap::Tilemap,
    matrix: Mat4,
    lighting: &GlobalLighting,
    sort_key: &crate::DrawSortKey,
) {
    for &cell in &map.cells {
        let tile = map.tile(cell);
        let Some(sprite) = tile.sprite else {
            continue;
        };
        let color = std::array::from_fn(|i| map.color[i] * tile.color[i]);
        let mut tile_quad = quad(
            sprite,
            matrix * map.tile_matrix(cell),
            lighting.tint(color, map.lighting, map.sorting_layer),
            false,
            false,
            [map.sorting_layer, map.sorting_order],
        );
        tile_quad.lighting = map.lighting;
        tile_quad.sort_key = sort_key.clone();
        quads.push(tile_quad);
    }
}

#[cfg(test)]
std::thread_local! {
    static READS: std::cell::Cell<Option<usize>> = const { std::cell::Cell::new(None) };
}

#[cfg(test)]
#[path = "sprite_quads_tests.rs"]
mod tests;
