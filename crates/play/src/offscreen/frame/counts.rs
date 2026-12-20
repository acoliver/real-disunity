//! Optional counts of the shader/mesh combinations named by the adapted records.

use rustc_hash::{FxHashMap, FxHashSet};

use worldrunner_render_program::ids::{MaterialId, MeshId, ShaderId};
use worldrunner_render_program::unity::offscreen::frame::{OffscreenFrame, Record};
use worldrunner_render_program::unity::shader::PassSelector;

use super::Mapper;
use crate::offscreen::ids;

#[derive(PartialEq, Eq, Hash)]
struct Key<'a> {
    material: MaterialId,
    shader: Option<ShaderId>,
    mesh: Option<MeshId>,
    pass: Pass<'a>,
    queue: i32,
}

#[derive(PartialEq, Eq, Hash)]
enum Pass<'a> {
    Index(usize),
    Select(&'a PassSelector),
}

impl<'a> From<&'a PassSelector> for Pass<'a> {
    fn from(selector: &'a PassSelector) -> Self {
        match selector {
            PassSelector::Index(index) => Self::Index(*index),
            _ => Self::Select(selector),
        }
    }
}

struct Counts<'a> {
    frame: &'a OffscreenFrame,
    originals: FxHashMap<MaterialId, MaterialId>,
    materials: FxHashSet<MaterialId>,
    meshes: FxHashSet<MeshId>,
    keys: FxHashSet<Key<'a>>,
}

impl<'a> Counts<'a> {
    fn draw(&mut self, id: MaterialId, mesh: Option<MeshId>, pass: Pass<'a>) {
        let Some(material) = self.frame.materials.get(&id) else {
            return;
        };
        let id = self.originals.get(&id).copied().unwrap_or(id);
        self.materials.insert(id);
        self.meshes.extend(mesh);
        self.keys.insert(Key {
            material: id,
            shader: material.shader,
            mesh,
            pass,
            queue: material.render_queue,
        });
    }

    fn camera(&mut self, id: worldrunner_render_program::ids::CameraId) {
        let camera = &self.frame.cameras[&id];
        for id in camera.renderers.iter() {
            if let Some(renderer) = self.frame.renderers.get(id)
                && camera.draws(*id, renderer.layer)
            {
                for &material in renderer.materials.iter() {
                    self.draw(material, Some(renderer.mesh), (&camera.pass).into());
                }
            }
        }
    }

    fn record(&mut self, record: &'a Record) {
        match record {
            Record::CameraRender { camera, .. } => self.camera(*camera),
            Record::Blit {
                material: Some(id),
                pass,
                ..
            } => {
                self.draw(*id, self.frame.blit_mesh, Pass::Index(*pass));
            }
            Record::Draws(list) => {
                for draw in &list.draws {
                    let Some(renderer) = self.frame.renderers.get(&draw.renderer) else {
                        continue;
                    };
                    if let Some(id) = draw
                        .material
                        .or_else(|| renderer.materials.get(draw.slot).copied())
                    {
                        self.draw(id, Some(renderer.mesh), (&*draw.pass).into());
                    }
                }
            }
            Record::Procedural(draw) => {
                for pass in &draw.passes {
                    self.draw(draw.material, None, pass.into());
                }
            }
            _ => (),
        }
    }
}

impl Mapper<'_> {
    pub(super) fn log_drain_counts(&self) {
        let mut counts = Counts {
            frame: &self.frame,
            originals: self
                .storage
                .kept
                .originals()
                .map(|(named, id)| (named, ids::material(id)))
                .collect(),
            materials: FxHashSet::default(),
            meshes: FxHashSet::default(),
            keys: FxHashSet::default(),
        };
        for record in &self.frame.records {
            counts.record(record);
        }
        eprintln!(
            "offscreen adapter: records={} renderers={} distinct_materials={} distinct_meshes={} distinct_keys={} renderer_keys={}",
            self.snapshot.work.len(),
            self.frame.renderers.len(),
            counts.materials.len(),
            counts.meshes.len(),
            counts.keys.len(),
            self.drain.slots.len(),
        );
    }
}
