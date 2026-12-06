use std::collections::{BTreeMap, BTreeSet};

use rustc_hash::FxHashSet;

use super::resources::{ResourceSections, renderer_materials};
use super::{
    CameraView, Frame, GraphicsSnapshot, RendererViews, WorldLight, camera_names, camera_views,
    light_views, rebuilt, renderer_views,
};
use crate::graphics::{
    CameraBuffers, MaterialId, OffscreenWork, RenderTextureId, WorldRenderTexture,
};
use crate::presentation_revisions::{
    ACTIVITY, ENABLED, HIERARCHY, PresentationChange, RECT, TRANSFORM,
};
use crate::{ComponentDesc, ComponentHandle, ObjectHandle, World, WorldError};
use crate::{PresentationChanges, PresentationCursor, PresentationKind, PresentationKinds};

#[derive(Clone)]
pub(in crate::graphics) struct RetainedSnapshot {
    scene: SceneSections,
    resources: ResourceSections,
    textures: BTreeMap<RenderTextureId, WorldRenderTexture>,
    texture_revision: u64,
}

impl Default for RetainedSnapshot {
    fn default() -> Self {
        Self::new()
    }
}

impl RetainedSnapshot {
    pub(in crate::graphics) const fn new() -> Self {
        Self {
            scene: SceneSections {
                cursor: PresentationCursor(0),
                cameras: None,
                lights: None,
                renderers: None,
            },
            resources: ResourceSections::new(),
            textures: BTreeMap::new(),
            texture_revision: 0,
        }
    }

    pub(super) fn read(
        &mut self,
        world: &mut World,
        frame: &Frame,
    ) -> Result<GraphicsSnapshot, WorldError> {
        self.update_textures(world);
        let mut snapshot = GraphicsSnapshot {
            render_textures: self.textures.clone(),
            ..Default::default()
        };
        if !frame.work.is_empty() {
            let materials = self.scene.copy_into(world, frame, &mut snapshot)?;
            self.resources
                .copy_into(world, frame, materials, &mut snapshot);
        }
        Ok(snapshot)
    }

    fn update_textures(&mut self, world: &mut World) {
        // Retirements are drained independently, even when the live map is already current.
        let revision = world.graphics.texture_revision;
        if self.texture_revision == revision {
            return;
        }
        self.textures
            .retain(|id, _| world.render_texture(*id).is_ok());
        for (id, texture) in world.render_textures() {
            if self
                .textures
                .get(&id)
                .is_none_or(|old| old.generation != texture.generation)
            {
                self.textures.insert(id, *texture);
            }
        }
        self.texture_revision = revision;
        rebuilt(world, "textures");
    }
}

#[derive(Clone)]
struct SceneSections {
    cursor: PresentationCursor,
    cameras: Option<SceneSection<CameraKey, Cameras>>,
    lights: Option<SceneSection<LightKey, Vec<WorldLight>>>,
    renderers: Option<SceneSection<RendererKey, Renderers>>,
}

#[derive(Clone)]
struct SceneSection<K, V> {
    key: K,
    value: V,
    poses: PoseDependencies,
}

type Cameras = BTreeMap<ComponentHandle, CameraView>;
type CameraBuffersByHandle = BTreeMap<ComponentHandle, Option<CameraBuffers>>;

#[derive(Clone, PartialEq)]
struct CameraKey {
    handles: CameraBuffersByHandle,
    layout: [u64; 2],
}

#[derive(Clone, PartialEq)]
struct LightKey {
    has_camera: bool,
    membership: [u64; 3],
    settings: u64,
}

#[derive(Clone)]
struct RendererKey {
    handles: Option<Vec<Vec<ComponentHandle>>>,
    revisions: RendererRevisions,
}

#[derive(Clone, PartialEq)]
struct RendererRevisions {
    layout: [u64; 4],
    drawable: u64,
    material_membership: u64,
    sprite_shader: u64,
}

impl RendererRevisions {
    fn read(world: &World) -> Self {
        let revisions = world.presentation_revisions();
        Self {
            layout: [
                revisions[HIERARCHY],
                revisions[RECT],
                revisions[ENABLED],
                revisions[ACTIVITY],
            ],
            drawable: world.graphics.drawable_epoch,
            material_membership: world.graphics.material_membership,
            sprite_shader: world.graphics.shader_revision,
        }
    }
}

#[derive(Clone)]
struct Renderers {
    views: RendererViews,
    materials: BTreeSet<MaterialId>,
}

#[derive(Clone, Default)]
struct PoseDependencies {
    ancestry: FxHashSet<ObjectHandle>,
    transform: u64,
}

impl PoseDependencies {
    fn new(transform: u64) -> Self {
        Self {
            transform,
            ..Self::default()
        }
    }

    fn add(&mut self, world: &World, object: ObjectHandle) {
        let mut node = Some(object);
        while let Some(object) = node {
            if !self.ancestry.insert(object) {
                break;
            }
            node = world.parent(object).ok().flatten();
        }
    }

    fn moved(&self, transform: u64, changes: &[PresentationChange]) -> bool {
        self.transform != transform && self.changed(changes, PresentationKind::Transform)
    }

    fn changed(&self, changes: &[PresentationChange], kind: PresentationKind) -> bool {
        changes
            .iter()
            .any(|change| change.kind == kind && self.ancestry.contains(&change.object))
    }
}

impl SceneSections {
    fn copy_into(
        &mut self,
        world: &mut World,
        frame: &Frame,
        snapshot: &mut GraphicsSnapshot,
    ) -> Result<&BTreeSet<MaterialId>, WorldError> {
        let (cursor, changes) = self.changes(world);
        let cameras = self.cameras(world, &frame.work, &changes);
        snapshot.cameras.clone_from(cameras);
        let lights = self.lights(world, !snapshot.cameras.is_empty(), &changes)?;
        snapshot.lights.clone_from(lights);
        self.update_renderers(world, &frame.captured.sets, &changes)?;
        self.cursor = cursor;
        let drawn = &self
            .renderers
            .as_ref()
            .expect("renderer section was updated")
            .value;
        drawn.views.copy_into(snapshot);
        Ok(&drawn.materials)
    }

    fn changes(&mut self, world: &World) -> (PresentationCursor, Vec<PresentationChange>) {
        let kinds = PresentationKinds::TRANSFORM_AND_RENDER;
        match world.changes_since(self.cursor, kinds) {
            PresentationChanges::Changes { cursor, changes } => (cursor, changes),
            PresentationChanges::FullResync { cursor } => {
                self.cameras = None;
                self.lights = None;
                self.renderers = None;
                (cursor, Vec::new())
            }
        }
    }

    fn cameras(
        &mut self,
        world: &mut World,
        work: &[OffscreenWork],
        changes: &[PresentationChange],
    ) -> &Cameras {
        let rev = world.presentation_revisions();
        let handles = camera_names(work)
            .map(|handle| (handle, world.camera_buffers(handle)))
            .collect();
        let key = CameraKey {
            handles,
            layout: [rev[RECT], rev[HIERARCHY]],
        };
        if self
            .cameras
            .as_ref()
            .is_none_or(|old| old.key != key || old.poses.moved(rev[TRANSFORM], changes))
        {
            let mut poses = PoseDependencies::new(rev[TRANSFORM]);
            let value = camera_views(world, key.handles.keys().copied(), |world, object| {
                poses.add(world, object);
            });
            self.cameras = Some(SceneSection { key, value, poses });
            rebuilt(world, "cameras");
        }
        &self
            .cameras
            .as_ref()
            .expect("camera section was updated")
            .value
    }

    fn lights(
        &mut self,
        world: &mut World,
        has_camera: bool,
        changes: &[PresentationChange],
    ) -> Result<&Vec<WorldLight>, WorldError> {
        let rev = world.presentation_revisions();
        let key = LightKey {
            has_camera,
            membership: [rev[ENABLED], rev[ACTIVITY], rev[HIERARCHY]],
            settings: world.graphics.light_settings_revision,
        };
        if self
            .lights
            .as_ref()
            .is_none_or(|old| old.key != key || old.poses.moved(rev[TRANSFORM], changes))
        {
            let mut poses = PoseDependencies::new(rev[TRANSFORM]);
            let value = if has_camera {
                light_views(world, |world, object| poses.add(world, object))?
            } else {
                Vec::new()
            };
            self.lights = Some(SceneSection { key, value, poses });
            rebuilt(world, "lights");
        }
        Ok(&self
            .lights
            .as_ref()
            .expect("light section was updated")
            .value)
    }

    fn update_renderers(
        &mut self,
        world: &mut World,
        handles: &[Vec<ComponentHandle>],
        changes: &[PresentationChange],
    ) -> Result<(), WorldError> {
        let rev = RendererRevisions::read(world);
        let transform = world.presentation_revisions()[TRANSFORM];
        let interpolating = world.has_step_poses() && handles.iter().any(|set| !set.is_empty());
        if !interpolating
            && self.renderers.as_ref().is_some_and(|old| {
                old.key.handles.as_deref() == Some(handles)
                    && old.key.revisions == rev
                    && !old.poses.moved(transform, changes)
                    && !old.poses.changed(changes, PresentationKind::Render)
            })
        {
            return Ok(());
        }
        let mut poses = PoseDependencies::new(transform);
        let mut seen = FxHashSet::default();
        for &handle in handles
            .iter()
            .flatten()
            .filter(|&&handle| seen.insert(handle))
        {
            if let Ok(component) = world.component(handle) {
                poses.add(world, component.object);
                if let ComponentDesc::MeshRenderer(renderer) = &component.desc
                    && let Some(root) = renderer.skin.root
                {
                    poses.add(world, root.bone);
                }
            }
        }
        let views = renderer_views(world, handles)?;
        let materials = renderer_materials(&views.views).collect();
        let key = RendererKey {
            // Clock-dependent results cannot be reused, even on the return to static poses.
            handles: (!interpolating).then(|| handles.to_vec()),
            revisions: RendererRevisions::read(world),
        };
        self.renderers = Some(SceneSection {
            key,
            value: Renderers { views, materials },
            poses,
        });
        rebuilt(world, "renderers");
        Ok(())
    }
}
