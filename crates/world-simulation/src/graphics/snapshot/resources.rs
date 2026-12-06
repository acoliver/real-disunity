use std::collections::{BTreeMap, BTreeSet};

use super::{Frame, GraphicsSnapshot, RendererView, rebuilt};
use crate::World;
use crate::graphics::{
    ComputeBufferId, ComputeShaderId, Environment, GlobalShaderState, MaterialId, OffscreenWork,
    ShaderId, WorldComputeBuffer, WorldComputeShader, WorldMaterial, WorldShader,
};

pub(super) fn material_names(work: &[OffscreenWork]) -> impl Iterator<Item = MaterialId> + '_ {
    work.iter().filter_map(|work| match work {
        OffscreenWork::Blit { material, .. } => *material,
        OffscreenWork::DrawMesh { material, .. }
        | OffscreenWork::DrawMeshBatch { material, .. }
        | OffscreenWork::DrawProcedural { material, .. } => Some(*material),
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
    pub(super) shaders: BTreeMap<ShaderId, WorldShader>,
    pub(super) materials: BTreeMap<MaterialId, WorldMaterial>,
}

fn named_material<'a>(
    world: &'a World,
    copies: &'a BTreeMap<MaterialId, WorldMaterial>,
    id: MaterialId,
) -> Option<&'a WorldMaterial> {
    copies.get(&id).or_else(|| world.material(id).ok())
}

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
                .entry(material.shader)
                .or_insert_with(|| shader.clone());
        }
        read.materials.insert(id, material.clone());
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
    pub(super) shaders: BTreeMap<ComputeShaderId, WorldComputeShader>,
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
    global: Option<GlobalShaderState>,
    environment_key: (u64, Option<[bool; 2]>),
    environment: Environment,
}

impl ResourceSections {
    pub(super) const fn new() -> Self {
        Self {
            material_key: Vec::new(),
            shader_revision: 0,
            selected: Materials {
                shaders: BTreeMap::new(),
                materials: BTreeMap::new(),
            },
            bound_buffers: BTreeSet::new(),
            buffer_key: Vec::new(),
            buffers: BTreeMap::new(),
            compute_key: None,
            compute: Compute {
                shaders: BTreeMap::new(),
                buffers: BTreeMap::new(),
            },
            global: None,
            environment_key: (0, None),
            environment: Environment::new(),
        }
    }

    pub(super) fn copy_into(
        &mut self,
        world: &mut World,
        frame: &Frame,
        renderer_names: &BTreeSet<MaterialId>,
        snapshot: &mut GraphicsSnapshot,
    ) {
        self.update_materials(world, frame, renderer_names);
        self.update_buffers(world);
        self.update_compute(world, &frame.work);
        self.update_lighting_state(world, frame.start.as_ref(), snapshot);
        snapshot.shaders.clone_from(&self.selected.shaders);
        snapshot.materials.clone_from(&self.selected.materials);
        snapshot.compute_shaders.clone_from(&self.compute.shaders);
        snapshot.compute_buffers.clone_from(&self.buffers);
        snapshot.compute_buffers.extend(
            self.compute
                .buffers
                .iter()
                .filter(|(id, _)| !self.buffers.contains_key(id))
                .map(|(&id, value)| (id, value.clone())),
        );
    }

    fn update_materials(
        &mut self,
        world: &mut World,
        frame: &Frame,
        renderer_names: &BTreeSet<MaterialId>,
    ) {
        let names: BTreeSet<_> = material_names(&frame.work)
            .chain(renderer_names.iter().copied())
            .collect();
        let key: Vec<(MaterialId, Option<u64>)> = names
            .iter()
            .map(|&id| {
                (
                    id,
                    named_material(world, &frame.copies, id).map(|held| held.generation),
                )
            })
            .collect();
        if self.material_key == key && self.shader_revision == world.graphics.shader_revision {
            return;
        }
        self.selected = read_materials(world, &frame.copies, &names);
        self.bound_buffers = self
            .selected
            .materials
            .values()
            .flat_map(|material| material.buffers.iter().map(|(_, id)| *id))
            .collect();
        self.material_key = key;
        self.shader_revision = world.graphics.shader_revision;
        rebuilt(world, "materials");
    }

    fn update_buffers(&mut self, world: &mut World) {
        let key = buffer_key(world, &self.bound_buffers);
        if self.buffer_key != key {
            self.buffers = read_buffers(world, &self.bound_buffers);
            self.buffer_key = key;
            rebuilt(world, "material buffers");
        }
    }

    fn update_compute(&mut self, world: &mut World, work: &[OffscreenWork]) {
        // Dispatch payloads stay in work. Only the resources they reach affect these descriptions.
        let names = ComputeNames::from_work(work);
        let key = names.key(world);
        if self.compute_key.as_ref() != Some(&key) {
            self.compute = names.read(world);
            self.compute_key = Some(key);
            rebuilt(world, "compute");
        }
    }

    fn update_lighting_state(
        &mut self,
        world: &mut World,
        start: Option<&GlobalShaderState>,
        snapshot: &mut GraphicsSnapshot,
    ) {
        // A cleared replay start can differ from the live state at the same generation.
        if let Some(start) = start {
            snapshot.global = Some(start.clone());
        } else {
            let live = world.global_shader_state();
            if self
                .global
                .as_ref()
                .is_none_or(|held| held.generation != live.generation)
            {
                self.global = Some(live.clone());
                rebuilt(world, "globals");
            }
            snapshot.global.clone_from(&self.global);
        }
        let key = world.environment_key();
        if self.environment_key != key {
            self.environment = world.live_environment();
            self.environment_key = key;
            rebuilt(world, "environment");
        }
        snapshot.environment.clone_from(&self.environment);
    }
}
