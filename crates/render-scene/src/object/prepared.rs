//! The objects' draws on the program runtime, prepared once and recorded every frame.
//!
//! A material's resources are lent to the runtime once, when the scene is uploaded: one
//! [`ImportTable`] per material holds the 576-byte material block, the surface maps, the sampler,
//! the contact heights and the impostor and wind textures. A
//! [`PreparedSet`] is made from a table the first time a runtime needs it, and every pipeline of
//! that runtime whose set-1 layout equals the set's shares it.
//!
//! A prepared pipeline holds the bind groups it sets, so the runtime path prepares one pipeline
//! for each pair of a [`PipelineKey`] and a material that a scene draws. Recording a pair
//! costs a pipeline change and a material change together: the pass sets the pipeline once for
//! the run of draws that share it (`draw::object_runtime`'s pass adapter), and the material's
//! group each time the material changes.
//! Nothing is built in a steady-state frame: pairs are made the first time a frame prepares for
//! a context, or the first time a draw needs one, and kept as long as the context lives.

pub(crate) mod declared;
#[cfg(test)]
mod test_hooks;
use crate::terrain::program::RuntimeTarget;
pub(crate) use declared::PreparedImportRefresh;
pub use declared::{ConstantsFault, GameProgramError};
use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use worldrunner_render_plan::{SceneAlphaMode, SceneBlend};

use wgpu::{BindGroupLayout, Buffer, Sampler, TextureView};
use worldrunner_render_gpu::submission::SubmissionAuthority;
use worldrunner_render_program::binding::EngineSemantic;
use worldrunner_render_program::error::ProgramError;
use worldrunner_render_program::runtime::{
    Import, ImportTable, Keepalive, PipelineDraw, PreparedPipeline, PreparedSet, ProgramRuntime,
};

use super::casting;
use super::layout::{GeometryLayout, vertex_layout};
use super::program::{Context, WeakContext, caster_key, semantic};
use crate::pipeline::{MATERIAL_UNIFORM_BYTES, PipelineKey};
use crate::terrain::program::WeakFamily;

fn named(name: &str) -> EngineSemantic {
    EngineSemantic::named(name)
}

/// The views one material's maps are bound through: albedo, normal, packed roughness and
/// metalness, ambient occlusion and self-illumination, then the relief depth, the impostor
/// borders and the wind field. A map the material lacks is the placeholder.
pub(crate) struct MaterialViews<'a> {
    pub maps: [&'a TextureView; 5],
    pub extra: [&'a TextureView; 3],
}

/// The semantics the views of [`MaterialViews`] are lent under, in the order of its `maps` and
/// then its `extra`.
const MAP_SEMANTICS: [&str; 8] = [
    semantic::ALBEDO,
    semantic::NORMAL,
    semantic::ROUGH_METAL,
    semantic::AMBIENT_OCCLUSION,
    semantic::SELF_ILLUMINATION,
    semantic::IMPOSTOR_DEPTH,
    semantic::IMPOSTOR_BORDERS,
    semantic::WIND_FIELD,
];

/// What the runtime is lent for one material: its views, its uniform block, its sampler and the
/// contact heights.
pub(crate) fn imports(
    views: &MaterialViews<'_>,
    uniform: &worldrunner_render_gpu::census::Tracked<Buffer>,
    sampler: &Sampler,
    heights: &worldrunner_render_gpu::census::Tracked<Buffer>,
) -> ImportTable {
    let mut table = ImportTable::new()
        .with(Import::buffer(
            named(semantic::MATERIAL),
            uniform.resource(),
        ))
        .with(Import::sampler(named(semantic::SAMPLER), sampler.clone()))
        .with(Import::buffer(
            named(semantic::CONTACT_HEIGHTS),
            heights.resource(),
        ));
    for (name, view) in MAP_SEMANTICS
        .into_iter()
        .zip(views.maps.into_iter().chain(views.extra))
    {
        table.insert(Import::texture(
            named(name),
            view.texture().clone(),
            view.clone(),
        ));
    }
    table
}

/// A material as the runtime is lent it: what it binds and the bytes of the uniform block in the
/// buffer it binds, which tell the shadow casters which materials they read alike.
pub(crate) struct LentMaterial {
    pub(crate) table: ImportTable,
    pub(crate) uniform: [u8; MATERIAL_UNIFORM_BYTES],
    pub(crate) alpha_mode: SceneAlphaMode,
}

/// The family, material and set-1 layout a set is made for. Programs whose set-1 slots are
/// equal share one layout object, so one set serves all of them.
type SetKey = (u64, usize, BindGroupLayout);

/// The context, pipeline index, material and geometry layout a pipeline is made for.
type PairKey = (u64, usize, usize, GeometryLayout);

/// The material sets and pipelines a scene's objects have prepared.
#[derive(Debug)]
pub(crate) struct PreparedObjects {
    authority: SubmissionAuthority,
    /// What each material lends. Held by every set and pipeline made from it.
    tables: Vec<Arc<ImportTable>>,
    alpha_modes: Vec<SceneAlphaMode>,
    /// The bytes of each material's uniform block that a shadow caster reads.
    caster_reads: Vec<Box<[u8]>>,
    /// The material whose group an unmasked caster binds for each material.
    caster_classes: Vec<usize>,
    /// The scene palette every table lends to the programs of skinned geometry.
    palette: Option<worldrunner_render_gpu::census::Tracked<Buffer>>,
    /// Sets are built against the runtime of a family, whose program fixes their layout, so they
    /// are kept per family and dropped when it is.
    sets: parking_lot::RwLock<BTreeMap<SetKey, (WeakFamily, PreparedSet)>>,
    /// Pipelines are kept per context and dropped when it is, so pipelines that a replay makes
    /// for one frame do not accumulate in the objects of a long-lived scene.
    pipelines: parking_lot::RwLock<BTreeMap<PairKey, (WeakContext, Arc<PreparedPipeline>)>>,
    /// The pair lists `prepare_pairs` found every pipeline of for a context, so a frame whose
    /// list is the one it prepared last looks up none of them.
    prepared: parking_lot::RwLock<Vec<PreparedList>>,
    /// How many times `pipeline` was asked for a pair.
    /// The game programs declared-format levels draw with.
    declared: declared::Declared,
    #[cfg(test)]
    lookups: crossbeam_utils::atomic::AtomicCell<usize>,
    /// How many times the caster classes were found.
    #[cfg(test)]
    pub(crate) classifications: usize,
    /// How many times `warm` was asked to prepare every material.
    #[cfg(test)]
    pub(crate) warms: crossbeam_utils::atomic::AtomicCell<usize>,
}

/// The pipeline index, material and vertex format of a pipeline a scene draws with.
pub(crate) type Pair = (usize, usize, GeometryLayout);

/// A list of pairs whose pipelines exist for one context.
#[derive(Debug)]
struct PreparedList {
    id: u64,
    context: WeakContext,
    pairs: Arc<[Pair]>,
}

impl PreparedObjects {
    pub(crate) fn authority(&self) -> &SubmissionAuthority {
        &self.authority
    }

    pub(crate) fn new(
        authority: SubmissionAuthority,
        materials: Vec<LentMaterial>,
        palette: Option<worldrunner_render_gpu::census::Tracked<Buffer>>,
    ) -> Self {
        let mut objects = Self {
            authority,
            tables: Vec::new(),
            alpha_modes: Vec::new(),
            caster_reads: Vec::new(),
            caster_classes: Vec::new(),
            palette,
            sets: parking_lot::RwLock::default(),
            pipelines: parking_lot::RwLock::default(),
            prepared: parking_lot::RwLock::default(),
            declared: declared::Declared::default(),
            #[cfg(test)]
            lookups: crossbeam_utils::atomic::AtomicCell::default(),
            #[cfg(test)]
            classifications: 0,
            #[cfg(test)]
            warms: crossbeam_utils::atomic::AtomicCell::default(),
        };
        objects.extend(materials);
        objects
    }

    #[cfg(test)]
    pub(crate) fn declared_program_counts(&self, format_id: u16) -> Vec<usize> {
        self.declared.program_counts(format_id)
    }

    pub(crate) fn skin_palette(&self) -> Option<worldrunner_render_gpu::census::Tracked<Buffer>> {
        self.palette.clone()
    }

    /// Writes `bytes` at `offset` of the scene palette, ahead of the next submitted frame.
    ///
    /// # Panics
    ///
    /// When the scene has no palette: only a scene with poses has a pose to write.
    pub(crate) fn write_palette(&self, offset: u64, bytes: &[u8]) {
        let palette = self
            .palette
            .as_ref()
            .expect("a scene with poses has a palette");
        self.authority.write_buffer(palette, offset, bytes);
    }

    /// Lends the scene palette through `table`, so that a skinned program of the material finds
    /// it. A static program does not declare the binding and ignores the entry.
    fn lend(&self, mut table: ImportTable) -> Arc<ImportTable> {
        if let Some(palette) = &self.palette {
            table.insert(Import::buffer(
                named(semantic::SKIN_PALETTE),
                palette.resource(),
            ));
        }
        Arc::new(table)
    }

    /// Adds the materials an append made resident.
    pub(crate) fn extend(&mut self, materials: Vec<LentMaterial>) {
        for material in materials {
            self.alpha_modes.push(material.alpha_mode);
            self.caster_reads.push(casting::read(&material.uniform));
            let lent = self.lend(material.table);
            self.tables.push(lent);
        }
        self.classify_casters();
    }

    /// Takes the resources each named material is now bound to, and forgets the sets and
    /// pipelines made from the old ones.
    pub(crate) fn replace(&mut self, replaced: Vec<(usize, ImportTable)>) {
        let owners: BTreeSet<_> = replaced.iter().map(|(material, _)| *material).collect();
        for (material, table) in replaced {
            self.tables[material] = self.lend(table);
        }
        self.classify_casters();
        self.sets
            .get_mut()
            .retain(|(_, owner, _), _| !owners.contains(owner));
        self.pipelines
            .get_mut()
            .retain(|(_, _, owner, _), _| !owners.contains(owner));
        self.prepared.get_mut().clear();
    }

    /// Finds the material whose group an unmasked caster binds, for every material.
    fn classify_casters(&mut self) {
        self.caster_classes = casting::classes(&self.caster_reads, &self.tables);
        #[cfg(test)]
        {
            self.classifications += 1;
        }
    }

    /// The pipeline index and material that a draw of `pipeline` and `material` records with in
    /// the passes of `context`. A forward pass records every draw as it is. A caster records the
    /// pipeline of the key it casts as, and an unmasked draw the material it reads as, so that
    /// materials the caster reads alike share one group and sort into one run. A `whole` draw of
    /// an opaque key, which no coverage or fade test drops a fragment of, records as the caster
    /// with no fragment stage, so that its cascade can test and write depth before any fragment
    /// runs. A cutout and an impostor keep the fragment stage they need.
    pub(crate) fn recorded_as(
        &self,
        context: &Context,
        pipeline: usize,
        material: usize,
        whole: bool,
    ) -> (usize, usize) {
        if !context.is_caster() {
            return (pipeline, material);
        }
        let key = caster_key(crate::pipeline::material_key(pipeline));
        let material = if key.masked {
            material
        } else {
            self.caster_classes[material]
        };
        let index = crate::pipeline::with_winding(key.index(), crate::pipeline::mirrored(pipeline));
        let depth_only =
            whole && !key.masked && !key.sampling.is_impostor() && context.casts_depth_only();
        (
            if depth_only {
                crate::pipeline::with_depth_only(index)
            } else {
                index
            },
            material,
        )
    }

    /// The index of the caster with no fragment stage that `index` has a form as, when a draw of
    /// it can be whole, so that the pipeline is made with the others and not by the first draw.
    fn depth_only_form(context: &Context, index: usize) -> Option<usize> {
        let key = crate::pipeline::material_key(index);
        (context.is_caster()
            && context.casts_depth_only()
            && !key.masked
            && !key.sampling.is_impostor())
        .then(|| crate::pipeline::with_depth_only(index))
    }

    pub(crate) fn blend(&self, material: usize) -> Option<SceneBlend> {
        match self.alpha_modes[material] {
            SceneAlphaMode::Blend(blend) => Some(blend),
            _ => None,
        }
    }

    pub(crate) fn casts_shadow(&self, material: usize) -> bool {
        self.blend(material).is_none_or(|blend| blend.cast_shadows)
    }

    pub(crate) fn accepts(&self, context: &Context, material: usize) -> bool {
        #[cfg(test)]
        crate::blend_work_tests::PAIR_FILTERS.with(|n| n.set(n.get() + 1));
        if context.is_caster() {
            self.casts_shadow(material)
        } else {
            self.blend(material).is_none()
        }
    }

    /// The prepared pipeline of the pair, made on first use and found in a map afterwards.
    ///
    /// # Errors
    /// Fails when the runtime refuses the program, the set or the pipeline.
    pub(crate) fn pipeline(
        &self,
        context: &Context,
        index: usize,
        material: usize,
        geometry: GeometryLayout,
    ) -> Result<Arc<PreparedPipeline>, ProgramError> {
        #[cfg(test)]
        self.lookups.store(self.lookups.load() + 1);
        let key = (context.id(), index, material, geometry);
        if let Some((_, ready)) = self.pipelines.read().get(&key) {
            return Ok(ready.clone());
        }
        self.pipelines.write().retain(|_, (owner, _)| owner.alive());
        self.sets.write().retain(|_, (owner, _)| owner.alive());
        let made = context.family().with_objects(
            RuntimeTarget {
                device: context.device(),
                authority: &self.authority,
            },
            |runtime| self.prepare(runtime, context, index, material, geometry),
        )?;
        let made = Arc::new(made);
        self.pipelines
            .write()
            .insert(key, (context.downgrade(), made.clone()));
        Ok(made)
    }

    /// Makes the pipeline of every pair in `pairs` for `context`, unless this very list was made
    /// for it already: a pipeline stays for as long as its context lives and until its
    /// material's resources are replaced, which forgets the lists.
    ///
    /// # Errors
    /// Fails when the runtime refuses the program, the set or a pipeline; the list is then not
    /// remembered.
    pub(crate) fn prepare_pairs(
        &self,
        context: &Context,
        pairs: &Arc<[Pair]>,
        filter_alpha: bool,
    ) -> Result<(), ProgramError> {
        let id = context.id();
        if self
            .prepared
            .read()
            .iter()
            .any(|list| list.id == id && Arc::ptr_eq(&list.pairs, pairs))
        {
            return Ok(());
        }
        if filter_alpha {
            self.prepare_pair_pipelines::<true>(context, pairs)?;
        } else {
            self.prepare_pair_pipelines::<false>(context, pairs)?;
        }
        let mut prepared = self.prepared.write();
        prepared.retain(|list| list.id != id && list.context.alive());
        prepared.push(PreparedList {
            id,
            context: context.downgrade(),
            pairs: Arc::clone(pairs),
        });
        Ok(())
    }

    fn prepare_pair_pipelines<const FILTER_ALPHA: bool>(
        &self,
        context: &Context,
        pairs: &[Pair],
    ) -> Result<(), ProgramError> {
        for &(index, material, geometry) in pairs {
            if FILTER_ALPHA && !self.accepts(context, material) {
                continue;
            }
            let (index, material) = self.recorded_as(context, index, material, false);
            self.pipeline(context, index, material, geometry)?;
            if let Some(depth_only) = Self::depth_only_form(context, index) {
                self.pipeline(context, depth_only, material, geometry)?;
            }
        }
        Ok(())
    }

    /// Prepares the material sets of every material for the runtime of `context`, so that the
    /// first frame finds them. A refusal is left for the draw that needs the pipeline to report.
    pub(crate) fn warm(&self, context: &Context) {
        #[cfg(test)]
        self.warms.fetch_add(1);
        if self.tables.is_empty() {
            return;
        }
        context.family().with_objects(
            RuntimeTarget {
                device: context.device(),
                authority: &self.authority,
            },
            |runtime| {
                let Ok(program) =
                    context.program(runtime, PipelineKey::ALL[0], GeometryLayout::Static)
                else {
                    return;
                };
                for material in 0..self.tables.len() {
                    if self.set(runtime, context, &program, material).is_err() {
                        return;
                    }
                }
            },
        );
    }

    fn prepare(
        &self,
        runtime: &mut ProgramRuntime,
        context: &Context,
        index: usize,
        material: usize,
        geometry: GeometryLayout,
    ) -> Result<PreparedPipeline, ProgramError> {
        let key = crate::pipeline::material_key(index);
        let program = context.program_at(runtime, index, geometry)?;
        let set_key = self.set(runtime, context, &program, material)?;
        let sets = self.sets.read();
        let layout = vertex_layout(context.previous_transforms(), geometry);
        let mut state = context.state(key);
        mirror(&mut state, index);
        let owners: [Keepalive; 1] = [self.tables[material].clone()];
        runtime.prepare_pipeline(
            &PipelineDraw {
                program: &program,
                state: &state,
                layout,
                bindings: &[],
                imports: &[],
                sets: &[&sets[&set_key].1],
                owners: &owners,
            },
            context.signature()?,
        )
    }

    /// Makes the set of `material` for the layout `program` has at set 1 if the family has none,
    /// and returns its key.
    fn set(
        &self,
        runtime: &mut ProgramRuntime,
        context: &Context,
        program: &worldrunner_render_program::runtime::GraphicsProgram,
        material: usize,
    ) -> Result<SetKey, ProgramError> {
        let layout = program
            .set_layout(1)
            .ok_or(ProgramError::UnknownSet { set: 1 })?
            .clone();
        let key = (context.family().id(), material, layout);
        let mut sets = self.sets.write();
        if let std::collections::btree_map::Entry::Vacant(vacant) = sets.entry(key.clone()) {
            let table = &self.tables[material];
            let owners: [Keepalive; 1] = [table.clone()];
            vacant.insert((
                context.family().downgrade(),
                runtime.prepare_set(program, 1, table, owners.to_vec())?,
            ));
        }
        Ok(key)
    }
}

/// Turns the front face of `state` for a mirrored pipeline `index`.
fn mirror(state: &mut worldrunner_render_program::state::RenderState, index: usize) {
    if crate::pipeline::mirrored(index) {
        use wgpu::FrontFace;
        state.raster.front_face = match state.raster.front_face {
            FrontFace::Ccw => FrontFace::Cw,
            FrontFace::Cw => FrontFace::Ccw,
        };
    }
}
