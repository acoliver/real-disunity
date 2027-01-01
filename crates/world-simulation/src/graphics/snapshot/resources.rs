use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use super::{Frame, GraphicsSnapshot, RendererView, SharedSection, rebuilt};
use crate::World;
use crate::graphics::{
    ComputeBufferId, ComputeShaderId, Environment, GlobalShaderState, MaterialId, OffscreenWork,
    ShaderId, TakePhase, WorldComputeBuffer, WorldComputeShader, WorldMaterial, WorldShader,
};

pub(super) fn material_names(work: &[OffscreenWork]) -> impl Iterator<Item = MaterialId> + '_ {
    work.iter().filter_map(|work| match work {
        OffscreenWork::Blit { material, .. } => *material,
        OffscreenWork::DrawMesh { material, .. }
        | OffscreenWork::DrawMeshIndirect { material, .. }
        | OffscreenWork::DrawMeshBatch { material, .. }
        | OffscreenWork::DrawProcedural { material, .. }
        | OffscreenWork::DrawSkybox { material, .. } => Some(*material),
        _ => None,
    })
}

pub(super) fn renderer_materials(views: &[RendererView]) -> impl Iterator<Item = MaterialId> + '_ {
    views
        .iter()
        .flat_map(|r| r.materials.iter().flatten().copied())
}

#[derive(Clone, Default)]
pub(super) struct Materials {
    pub(super) shaders: super::SharedSection<BTreeMap<ShaderId, WorldShader>>,
    pub(super) materials: super::SharedSection<BTreeMap<MaterialId, Arc<WorldMaterial>>>,
}

#[cfg(any(test, all(debug_assertions, feature = "verify-graphics-snapshot")))]
fn named_material<'a>(
    world: &'a World,
    copies: &'a BTreeMap<MaterialId, WorldMaterial>,
    id: MaterialId,
) -> Option<&'a WorldMaterial> {
    copies.get(&id).or_else(|| world.material(id).ok())
}

#[cfg(any(test, all(debug_assertions, feature = "verify-graphics-snapshot")))]
pub(super) fn read_materials(
    world: &World,
    copies: &BTreeMap<MaterialId, WorldMaterial>,
    named: &BTreeSet<MaterialId>,
) -> Materials {
    let mut read = Materials::default();
    for &id in named {
        let Some(material) = named_material(world, copies, id) else {
            continue;
        };
        if let Ok(shader) = world.shader(material.shader) {
            read.shaders
                .make_mut()
                .entry(material.shader)
                .or_insert_with(|| shader.clone());
        }
        read.materials
            .make_mut()
            .insert(id, Arc::new(material.clone()));
    }
    read
}

#[derive(Clone, Default)]
pub(super) struct ComputeNames {
    shaders: BTreeSet<ComputeShaderId>,
    buffers: BTreeSet<ComputeBufferId>,
}

impl ComputeNames {
    pub(super) fn from_work(work: &[OffscreenWork]) -> Self {
        let mut names = Self::default();
        for record in work {
            match record {
                OffscreenWork::DrawMeshBatch { batch, .. } => {
                    names.buffers.insert(batch.buffer);
                }
                OffscreenWork::DrawMeshIndirect { args, .. } => {
                    names.buffers.insert(*args);
                }
                OffscreenWork::Dispatch {
                    shader, bindings, ..
                } => {
                    names.shaders.insert(*shader);
                    names
                        .buffers
                        .extend(bindings.buffers.iter().map(|(_, id)| *id));
                }
                _ => {}
            }
        }
        names
    }

    pub(super) fn read(&self, world: &World) -> Compute {
        Compute {
            shaders: self
                .shaders
                .iter()
                .filter_map(|&id| {
                    world
                        .compute_shader(id)
                        .ok()
                        .map(|value| (id, value.clone()))
                })
                .collect(),
            buffers: read_buffers(world, &self.buffers),
        }
    }

    fn key(&self, world: &World) -> ComputeKey {
        ComputeKey {
            shaders: self
                .shaders
                .iter()
                .map(|&id| {
                    (
                        id,
                        world.compute_shader(id).ok().map(|held| held.generation),
                    )
                })
                .collect(),
            buffers: buffer_key(world, &self.buffers),
        }
    }
}

#[derive(Clone, Default)]
pub(super) struct Compute {
    pub(super) shaders: super::SharedSection<BTreeMap<ComputeShaderId, WorldComputeShader>>,
    pub(super) buffers: BTreeMap<ComputeBufferId, WorldComputeBuffer>,
}

fn read_buffers(world: &World, names: &BTreeSet<ComputeBufferId>) -> Buffers {
    names
        .iter()
        .filter_map(|&id| {
            world
                .compute_buffer(id)
                .ok()
                .map(|value| (id, value.clone()))
        })
        .collect()
}

fn buffer_key(
    world: &World,
    names: &BTreeSet<ComputeBufferId>,
) -> Vec<(ComputeBufferId, Option<u64>)> {
    names
        .iter()
        .map(|&id| {
            (
                id,
                world.compute_buffer(id).ok().map(|held| held.generation),
            )
        })
        .collect()
}

type Buffers = BTreeMap<ComputeBufferId, WorldComputeBuffer>;

#[derive(Clone, PartialEq)]
struct ComputeKey {
    shaders: Vec<(ComputeShaderId, Option<u64>)>,
    buffers: Vec<(ComputeBufferId, Option<u64>)>,
}

#[derive(Clone)]
pub(super) struct ResourceSections {
    material_key: Vec<(MaterialId, Option<u64>)>,
    shader_revision: u64,
    selected: Materials,
    bound_buffers: BTreeSet<ComputeBufferId>,
    buffer_key: Vec<(ComputeBufferId, Option<u64>)>,
    buffers: Buffers,
    compute_key: Option<ComputeKey>,
    compute: Compute,
    /// The buffers of `buffers` and of `compute`, which every snapshot of the frame shares until
    /// either changes. A buffer's contents are the world's own bytes, so this copies none.
    table: super::SharedSection<Buffers>,
    global: SharedSection<Option<GlobalShaderState>>,
    environment_key: (u64, Option<[bool; 2]>),
    environment: super::SharedSection<Environment>,
}

impl ResourceSections {
    pub(super) fn new() -> Self {
        Self {
            material_key: Vec::new(),
            shader_revision: 0,
            selected: Materials {
                shaders: super::SharedSection::new(BTreeMap::new()),
                materials: super::SharedSection::new(BTreeMap::new()),
            },
            bound_buffers: BTreeSet::new(),
            buffer_key: Vec::new(),
            buffers: BTreeMap::new(),
            compute_key: None,
            compute: Compute::default(),
            table: super::SharedSection::default(),
            global: super::SharedSection::default(),
            environment_key: (0, None),
            environment: Environment::new().into(),
        }
    }

    pub(super) fn copy_into(
        &mut self,
        world: &mut World,
        frame: &Frame,
        renderer_names: &BTreeSet<MaterialId>,
        snapshot: &mut GraphicsSnapshot,
    ) {
        let started = world.graphics.phase_start();
        self.update_materials(world, frame, renderer_names);
        world.graphics.phase_end(TakePhase::Materials, started);
        let started = world.graphics.phase_start();
        let bound_changed = self.update_buffers(world);
        world.graphics.phase_end(TakePhase::Buffers, started);
        let started = world.graphics.phase_start();
        let compute_changed = self.update_compute(world, &frame.work);
        world.graphics.phase_end(TakePhase::Compute, started);
        if bound_changed || compute_changed {
            self.table = self.merged_buffers().into();
        }
        let started = world.graphics.phase_start();
        // A cleared replay start can differ from the live state at the same generation.
        // Frame::attach_to moves replay starts without consulting the live cache.
        if frame.start.is_none() {
            let (global, refreshed) = self.live_globals(world.global_shader_state());
            snapshot.global = global;
            if refreshed {
                rebuilt(world, "globals");
            }
        }
        self.update_environment(world, snapshot);
        world
            .graphics
            .phase_end(TakePhase::GlobalEnvironment, started);
        let started = world.graphics.phase_start();
        snapshot.shaders.clone_from(&self.selected.shaders);
        snapshot.materials.clone_from(&self.selected.materials);
        snapshot.compute_shaders.clone_from(&self.compute.shaders);
        snapshot.compute_buffers.clone_from(&self.table);
        copy_frame_materials(world, &frame.copies, snapshot);
        world.graphics.phase_end(TakePhase::CopyResources, started);
    }

    fn update_materials(
        &mut self,
        world: &mut World,
        frame: &Frame,
        renderer_names: &BTreeSet<MaterialId>,
    ) {
        let names: BTreeSet<_> = material_names(&frame.work)
            .chain(renderer_names.iter().copied())
            .filter(|id| !frame.copies.contains_key(id))
            .collect();
        let key: Vec<(MaterialId, Option<u64>)> = names
            .iter()
            .map(|&id| (id, world.material(id).ok().map(|held| held.generation)))
            .collect();
        if self.material_key == key && self.shader_revision == world.graphics.shader_revision {
            return;
        }
        self.refresh_live_materials(world, &names);
        self.bound_buffers = self
            .selected
            .materials
            .values()
            .flat_map(|material| material_buffers(material))
            .collect();
        self.material_key = key;
        self.shader_revision = world.graphics.shader_revision;
        rebuilt(world, "materials");
    }

    fn refresh_live_materials(&mut self, world: &World, names: &BTreeSet<MaterialId>) {
        self.selected
            .materials
            .make_mut()
            .retain(|id, _| names.contains(id));
        self.selected.shaders.make_mut().clear();
        for &id in names {
            let Ok(material) = world.material(id) else {
                self.selected.materials.make_mut().remove(&id);
                continue;
            };
            if self
                .selected
                .materials
                .get(&id)
                .is_none_or(|held| held.generation != material.generation)
            {
                self.selected
                    .materials
                    .make_mut()
                    .insert(id, Arc::new(material.clone()));
            }
            if let Ok(shader) = world.shader(material.shader) {
                self.selected
                    .shaders
                    .make_mut()
                    .entry(material.shader)
                    .or_insert_with(|| shader.clone());
            }
        }
    }

    /// Every buffer the selected materials bind or a dispatch names. Both were read from the world
    /// in this take, so a buffer both name is the same copy.
    fn merged_buffers(&self) -> Buffers {
        let mut table = self.buffers.clone();
        for (&id, buffer) in &self.compute.buffers {
            table.entry(id).or_insert_with(|| buffer.clone());
        }
        table
    }

    fn update_buffers(&mut self, world: &mut World) -> bool {
        let key = buffer_key(world, &self.bound_buffers);
        if self.buffer_key == key {
            return false;
        }
        self.buffers = read_buffers(world, &self.bound_buffers);
        self.buffer_key = key;
        rebuilt(world, "material buffers");
        true
    }

    fn update_compute(&mut self, world: &mut World, work: &[OffscreenWork]) -> bool {
        // Dispatch payloads stay in work. Only the resources they reach affect these descriptions.
        let names = ComputeNames::from_work(work);
        let key = names.key(world);
        if self.compute_key.as_ref() == Some(&key) {
            return false;
        }
        self.compute = names.read(world);
        self.compute_key = Some(key);
        rebuilt(world, "compute");
        true
    }

    pub(super) fn live_globals(
        &mut self,
        live: &GlobalShaderState,
    ) -> (SharedSection<Option<GlobalShaderState>>, bool) {
        let refreshed = self
            .global
            .as_ref()
            .is_none_or(|held| held.generation != live.generation);
        if refreshed {
            self.global = Some(live.clone()).into();
        }
        (self.global.clone(), refreshed)
    }

    fn update_environment(&mut self, world: &mut World, snapshot: &mut GraphicsSnapshot) {
        let key = world.environment_key();
        if self.environment_key != key {
            self.environment = world.live_environment().into();
            self.environment_key = key;
            rebuilt(world, "environment");
        }
        snapshot.environment.clone_from(&self.environment);
    }
}

fn material_buffers(material: &WorldMaterial) -> impl Iterator<Item = ComputeBufferId> + '_ {
    material.buffers.iter().map(|(_, id)| *id)
}

fn copy_frame_materials(
    world: &World,
    versions: &BTreeMap<MaterialId, WorldMaterial>,
    snapshot: &mut GraphicsSnapshot,
) {
    // The draw records alone own these IDs. The next take can never name these versions.
    for (&id, material) in versions {
        if !snapshot.shaders.contains_key(&material.shader)
            && let Ok(shader) = world.shader(material.shader)
        {
            snapshot
                .shaders
                .make_mut()
                .insert(material.shader, shader.clone());
        }
        for buffer in material_buffers(material) {
            super::copy_buffer(&mut snapshot.compute_buffers, world, buffer);
        }
        snapshot
            .materials
            .make_mut()
            .insert(id, Arc::new(material.clone()));
    }
}
