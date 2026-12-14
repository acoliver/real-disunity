use super::Group;
use std::collections::{BTreeMap, BTreeSet};

use rustc_hash::FxHashSet;

use super::renderers::RetainedRenderers;
use super::resources::ResourceSections;
use super::{
    Camera, CameraView, Frame, GraphicsSnapshot, WorldLight, camera_component, camera_names,
    camera_views, light_views, rebuilt,
};
use crate::graphics::{
    CameraBuffers, MaterialId, OffscreenWork, RenderTextureId, TakePhase, WorldRenderTexture,
};
use crate::presentation_revisions::{ACTIVITY, ENABLED, HIERARCHY, PresentationChange, TRANSFORM};
use crate::{ComponentHandle, ObjectHandle, World, WorldError};
use crate::{PresentationChanges, PresentationCursor, PresentationKind, PresentationKinds};

#[derive(Clone)]
pub(in crate::graphics) struct RetainedSnapshot {
    scene: SceneSections,
    pub(super) resources: ResourceSections,
    textures: super::SharedSection<BTreeMap<RenderTextureId, WorldRenderTexture>>,
    texture_revision: u64,
}

impl Default for RetainedSnapshot {
    fn default() -> Self {
        Self::new()
    }
}

impl RetainedSnapshot {
    pub(in crate::graphics) fn new() -> Self {
        Self {
            scene: SceneSections {
                cursor: PresentationCursor(0),
                cameras: None,
                lights: None,
                renderers: None,
            },
            resources: ResourceSections::new(),
            textures: super::SharedSection::new(BTreeMap::new()),
            texture_revision: 0,
        }
    }

    pub(super) fn read(
        &mut self,
        world: &mut World,
        frame: &Frame,
    ) -> Result<GraphicsSnapshot, WorldError> {
        let textures = world.graphics.phase_start();
        self.update_textures(world);
        let mut snapshot = GraphicsSnapshot {
            render_textures: self.textures.clone(),
            ..Default::default()
        };
        world.graphics.phase_end(TakePhase::Textures, textures);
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
        let textures = self.textures.make_mut();
        textures.retain(|id, _| world.render_texture(*id).is_ok());
        for (id, texture) in world.render_textures() {
            if textures
                .get(&id)
                .is_none_or(|old| old.generation != texture.generation)
            {
                textures.insert(id, *texture);
            }
        }
        self.texture_revision = revision;
        world.graphics.snapshot_revisions.changed(Group::Textures);
        rebuilt(world, "textures");
    }
}

#[derive(Clone)]
struct SceneSections {
    cursor: PresentationCursor,
    cameras: Option<SceneSection<BTreeMap<ComponentHandle, CameraInputs>, Cameras>>,
    lights: Option<SceneSection<LightKey, Vec<WorldLight>>>,
    renderers: Option<RetainedRenderers>,
}

#[derive(Clone)]
struct SceneSection<K, V> {
    key: K,
    value: super::SharedSection<V>,
    poses: PoseDependencies,
}

type Cameras = BTreeMap<ComponentHandle, CameraView>;

#[derive(Clone, PartialEq)]
struct CameraInputs {
    settings: Camera,
    buffers: Option<CameraBuffers>,
}

#[derive(Clone, PartialEq)]
struct LightKey {
    has_camera: bool,
    membership: [u64; 3],
    settings: u64,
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

    fn camera_changed(&self, changes: &[PresentationChange]) -> bool {
        changes.iter().any(|change| {
            matches!(
                change.kind,
                PresentationKind::Transform | PresentationKind::Rect | PresentationKind::Hierarchy
            ) && self.ancestry.contains(&change.object)
        })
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
        let started = world.graphics.phase_start();
        let (cursor, changes) = self.changes(world);
        world.graphics.phase_end(TakePhase::Changes, started);
        let started = world.graphics.phase_start();
        let cameras = self.cameras(world, &frame.work, &changes);
        snapshot.cameras.clone_from(cameras);
        world.graphics.phase_end(TakePhase::Cameras, started);
        let started = world.graphics.phase_start();
        let lights = self.lights(world, !snapshot.cameras.is_empty(), &changes);
        world.graphics.phase_end(TakePhase::Lights, started);
        snapshot.lights.clone_from(lights?);
        RetainedRenderers::update(&mut self.renderers, world, &frame.captured.sets, &changes)?;
        self.cursor = cursor;
        let started = world.graphics.phase_start();
        let drawn = &self
            .renderers
            .as_ref()
            .expect("renderer section was updated");
        let materials = drawn.copy_into(snapshot);
        world.graphics.phase_end(TakePhase::CopyRenderers, started);
        Ok(materials)
    }

    fn changes(&mut self, world: &World) -> (PresentationCursor, Vec<PresentationChange>) {
        let kinds = PresentationKinds::ALL;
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
    ) -> &super::SharedSection<Cameras> {
        let rev = world.presentation_revisions();
        let key: BTreeMap<_, _> = camera_names(work)
            .filter_map(|handle| {
                let (_, settings) = camera_component(world, handle)?;
                Some((
                    handle,
                    CameraInputs {
                        settings: *settings,
                        buffers: world.camera_buffers(handle),
                    },
                ))
            })
            .collect();
        if self
            .cameras
            .as_ref()
            .is_none_or(|old| old.key != key || old.poses.camera_changed(changes))
        {
            let mut poses = PoseDependencies::new(rev[TRANSFORM]);
            let value = camera_views(world, key.keys().copied(), |world, object| {
                poses.add(world, object);
            });
            self.cameras = Some(SceneSection {
                key,
                value: value.into(),
                poses,
            });
            world.graphics.snapshot_revisions.changed(Group::Cameras);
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
    ) -> Result<&super::SharedSection<Vec<WorldLight>>, WorldError> {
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
            self.lights = Some(SceneSection {
                key,
                value: value.into(),
                poses,
            });
            world.graphics.snapshot_revisions.changed(Group::Lights);
            rebuilt(world, "lights");
        }
        Ok(&self
            .lights
            .as_ref()
            .expect("light section was updated")
            .value)
    }
}
