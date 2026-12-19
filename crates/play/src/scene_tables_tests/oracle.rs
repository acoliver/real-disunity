//! The scene tables as they were before updates followed changed objects only: every update
//! walks every object. The equivalence tests run it beside the real tables as the reference for
//! what an update must produce.
use std::collections::{BTreeMap, BTreeSet};

use worldrunner_disunity_runtime::MeshObjectView;
use worldrunner_render_plan::{
    MaterialHandle, MeshHandle, SceneAppend, SceneObject, SceneTint, SceneValidationError,
    TextureHandle,
};
use worldrunner_scene_viewer::{ObjectId, SceneObjectEdit};

use super::{Changes, FrameContent, FrameUpdate};
use crate::scene_census::{FrameCensus, LeftOut, SubstitutionCensus, WhiteReason};
use crate::scene_tables::{Skipped, WHITE, WHITE_TINT, material_on, tint_channel};
use crate::scene_transform::scene_transform;

pub(super) struct OldTables {
    texture_index: BTreeMap<u64, u32>,
    material_index: BTreeMap<u32, u32>,
    mesh_index: BTreeMap<u64, u32>,
    textures: u32,
    materials: u32,
    meshes: u32,
    pending: SceneAppend,
    placed: BTreeMap<u64, (ObjectId, SceneObject)>,
    object_views: BTreeMap<u64, MeshObjectView>,
    object_white: BTreeMap<u64, Option<WhiteReason>>,
    next_id: u64,
    stale: Changes,
    pub(super) census: SubstitutionCensus,
}

impl OldTables {
    pub(super) fn new() -> Self {
        Self {
            texture_index: BTreeMap::new(),
            material_index: BTreeMap::from([(WHITE, WHITE)]),
            mesh_index: BTreeMap::new(),
            textures: 1,
            materials: 1,
            meshes: 0,
            pending: SceneAppend::default(),
            placed: BTreeMap::new(),
            object_views: BTreeMap::new(),
            object_white: BTreeMap::new(),
            next_id: 0,
            stale: Changes::default(),
            census: SubstitutionCensus::default(),
        }
    }

    pub(super) fn update(
        &mut self,
        objects: &[MeshObjectView],
        content: &impl FrameContent,
        changes: &Changes,
    ) -> FrameUpdate {
        self.note_changes(changes);
        let mut resolved = BTreeMap::new();
        let mut skipped = Vec::new();
        let mut census = FrameCensus::default();
        let live: BTreeSet<_> = objects.iter().map(|view| view.object).collect();
        self.object_views
            .retain(|identity, _| live.contains(identity));
        self.object_white
            .retain(|identity, _| live.contains(identity));
        let mut prepared_objects = 0;
        for view in objects {
            let changed_texture = view
                .slots
                .iter()
                .any(|slot| changes.textures.contains(&slot.texture));
            let reusable = !changed_texture
                && self.object_views.get(&view.object) == Some(view)
                && self.placed.contains_key(&view.object)
                && content.mesh(view.mesh).is_some();
            if reusable {
                let (_, object) = self.placed[&view.object];
                census.drawn(self.object_white[&view.object]);
                census.slots_not_drawn(view.slots.len().saturating_sub(1));
                resolved.insert(view.object, object);
            } else {
                prepared_objects += 1;
                match self.place(view, content, &mut census) {
                    Ok(Some(object)) => {
                        resolved.insert(view.object, object);
                    }
                    Ok(None) => {}
                    Err(reason) => skipped.push(Skipped {
                        object: view.object,
                        reason,
                    }),
                }
            }
            if self.object_views.get(&view.object) != Some(view) {
                self.object_views.insert(view.object, view.clone());
            }
        }
        self.census.end_frame(census);
        let append = std::mem::take(&mut self.pending);
        FrameUpdate {
            append: (!append.is_empty()).then_some(append),
            replaced_textures: self.replaced_textures(content),
            replaced_meshes: self.replaced_meshes(content),
            edits: self.diff(&resolved),
            skipped,
            prepared_objects,
        }
    }

    fn note_changes(&mut self, changes: &Changes) {
        self.stale.meshes.extend(
            changes
                .meshes
                .iter()
                .filter(|identity| self.mesh_index.contains_key(identity)),
        );
        self.stale.textures.extend(
            changes
                .textures
                .iter()
                .filter(|identity| self.texture_index.contains_key(identity)),
        );
    }

    fn replaced_textures(
        &mut self,
        content: &impl FrameContent,
    ) -> Vec<(TextureHandle, worldrunner_render_plan::SceneTexture)> {
        std::mem::take(&mut self.stale.textures)
            .into_iter()
            .filter_map(|identity| {
                let index = *self.texture_index.get(&identity)?;
                let texture = content.texture(identity)?.clone();
                Some((TextureHandle::from_raw(index), texture))
            })
            .collect()
    }

    fn replaced_meshes(
        &mut self,
        content: &impl FrameContent,
    ) -> Vec<(MeshHandle, worldrunner_render_plan::SceneMesh)> {
        std::mem::take(&mut self.stale.meshes)
            .into_iter()
            .filter_map(|identity| {
                let index = *self.mesh_index.get(&identity)?;
                let mesh = content.mesh(identity)?.clone();
                Some((MeshHandle::from_raw(index), mesh))
            })
            .collect()
    }

    fn place(
        &mut self,
        view: &MeshObjectView,
        content: &impl FrameContent,
        census: &mut FrameCensus,
    ) -> Result<Option<SceneObject>, String> {
        let transform = scene_transform(&view.local_to_world).map_err(|error| error.to_string())?;
        let mesh = match self.mesh_handle(view.mesh, content) {
            Ok(mesh) => mesh,
            Err(reason) => {
                census.left_out(reason);
                return Ok(None);
            }
        };
        let slot = view.slots.first();
        let (texture, white) = match slot {
            Some(slot) => self.texture_handle(slot.texture, content),
            None => (WHITE, Some(WhiteReason::NoMaterialSlot)),
        };
        let material = self
            .material_handle(texture)
            .map_err(|error| error.to_string())?;
        let tint = slot.map_or([WHITE_TINT; 3], |slot| {
            [slot.color[0], slot.color[1], slot.color[2]].map(tint_channel)
        });
        let tint = SceneTint::new(tint).map_err(|error| error.to_string())?;
        census.drawn(white);
        self.object_white.insert(view.object, white);
        census.slots_not_drawn(view.slots.len().saturating_sub(1));
        Ok(Some(
            SceneObject::new(
                transform,
                MeshHandle::from_raw(mesh),
                MaterialHandle::from_raw(material),
            )
            .with_tint(tint),
        ))
    }

    fn mesh_handle(&mut self, identity: u64, content: &impl FrameContent) -> Result<u32, LeftOut> {
        let mesh = content.mesh(identity).ok_or(LeftOut::MeshNotArrived)?;
        if let Some(index) = self.mesh_index.get(&identity) {
            return Ok(*index);
        }
        let index = self.meshes;
        self.meshes = index.checked_add(1).ok_or(LeftOut::MeshHandleOverflow)?;
        self.pending.meshes.push(mesh.clone());
        self.mesh_index.insert(identity, index);
        Ok(index)
    }

    fn texture_handle(
        &mut self,
        identity: u64,
        content: &impl FrameContent,
    ) -> (u32, Option<WhiteReason>) {
        if identity == 0 {
            return (WHITE, Some(WhiteReason::TextureZero));
        }
        if let Some(index) = self.texture_index.get(&identity) {
            return (*index, None);
        }
        let Some(texture) = content.texture(identity).cloned() else {
            return (WHITE, Some(content.missing_texture(identity)));
        };
        let index = self.textures;
        let Some(next) = index.checked_add(1) else {
            return (WHITE, Some(WhiteReason::HandleOverflow));
        };
        self.textures = next;
        self.pending.textures.push(texture);
        self.texture_index.insert(identity, index);
        (index, None)
    }

    fn material_handle(&mut self, texture: u32) -> Result<u32, SceneValidationError> {
        if let Some(index) = self.material_index.get(&texture) {
            return Ok(*index);
        }
        let material = material_on(texture)?;
        let index = self.materials;
        self.materials = index
            .checked_add(1)
            .ok_or(SceneValidationError::ArithmeticOverflow {
                part: "material table",
            })?;
        self.pending.materials.push(material);
        self.material_index.insert(texture, index);
        Ok(index)
    }

    fn diff(&mut self, wanted: &BTreeMap<u64, SceneObject>) -> Vec<SceneObjectEdit> {
        let mut edits = Vec::new();
        self.placed.retain(|identity, (id, _)| {
            let kept = wanted.contains_key(identity);
            if !kept {
                edits.push(SceneObjectEdit::Remove(*id));
            }
            kept
        });
        for (identity, object) in wanted {
            match self.placed.get_mut(identity) {
                None => {
                    let id = ObjectId(self.next_id);
                    self.next_id += 1;
                    self.placed.insert(*identity, (id, *object));
                    edits.push(SceneObjectEdit::Add {
                        id,
                        object: *object,
                    });
                }
                Some((id, held)) if held != object => {
                    *held = *object;
                    edits.push(SceneObjectEdit::Replace {
                        id: *id,
                        object: *object,
                    });
                }
                Some(_) => {}
            }
        }
        edits
    }
}
