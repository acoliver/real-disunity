//! The terrain's draws on the program runtime, prepared once and recorded every frame.
//!
//! A frame records one prepared pipeline and, for each chunk, one geometry. Nothing is built in
//! a steady-state frame: the pipelines and the material sets are made the first time a draw needs
//! them and kept as long as the terrain, and the geometry of a streamed chunk is made when the
//! chunk is uploaded and kept as long as the chunk is resident.
//!
//! Recording is `2 + 4C` commands for C chunks (`3 + 4C` under a shadow map): the pipeline and
//! the material group once, then per chunk two vertex buffers, the index buffer and the draw.
//! The engine's sets are bound by the pass.

#[cfg(test)]
mod test_hooks;
use crate::terrain::program::RuntimeTarget;
use std::collections::BTreeMap;
use std::sync::Arc;

use wgpu::{Buffer, Sampler, Texture, TextureView};
use worldrunner_render_gpu::submission::SubmissionAuthority;
use worldrunner_render_program::binding::EngineSemantic;
use worldrunner_render_program::error::ProgramError;
use worldrunner_render_program::runtime::{
    GeometryDraw, GraphicsProgram, Import, ImportTable, ImportedGeometry, ImportedIndices,
    Keepalive, PipelineDraw, PreparedPipeline, PreparedSet, ProgramRuntime, VertexBufferSpec,
    VertexLayoutSpec,
};

use super::program::{Context, Surface, WeakContext, semantic};
use super::streaming::TerrainChunk;
use crate::geometry::{
    DRAW_INSTANCE_STRIDE, VERTEX_STRIDE, draw_instance_attributes, vertex_attributes,
};
use crate::terrain::pages::layered_gpu::textures::ResidentSource;

/// What the terrain lends to the runtime, held by every draw made from it.
#[derive(Debug)]
pub(crate) struct Resources {
    pub uniform: worldrunner_render_gpu::census::Tracked<Buffer>,
    pub planes: worldrunner_render_gpu::census::Tracked<Buffer>,
    pub sampler: Sampler,
    pub grid: worldrunner_render_gpu::census::Tracked<Texture>,
    pub grid_view: TextureView,
    /// Albedo, normal and roughness-metallic arrays with their array views.
    pub palettes: Vec<(
        worldrunner_render_gpu::census::Tracked<Texture>,
        TextureView,
    )>,
    /// The layered source's GPU copies, present while the camera passes draw the terrain.
    pub layered: parking_lot::RwLock<Option<Arc<ResidentSource>>> ,
    /// The scene's own shared terrain, whose surface table names the textures that the engine
    /// copies into a game's material arrays.
    pub scene: Arc<worldrunner_render_plan::SceneTerrain>,
}

/// The page cache and one page table, which the pages surfaces read.
pub(crate) struct Pages {
    pub texture: Texture,
    pub view: TextureView,
    pub table: Buffer,
}

/// What a draw needs to find or make its pipeline.
pub(crate) struct Request<'a> {
    pub context: &'a Context,
    pub authority: &'a SubmissionAuthority,
    pub resources: &'a Arc<Resources>,
    pub surface: Surface,
    /// The frame slot of the page table a pages surface reads; zero otherwise.
    pub slot: usize,
    pub pages: &'a dyn Fn() -> Pages,
}

/// The context, surface source and page-table slot a set or pipeline is made for.
type SetKey = (u64, Surface, usize);

/// The pipelines, sets and mesh geometry a terrain has prepared.
#[derive(Debug, Default)]
pub(crate) struct PreparedTerrain {
    /// Sets are built against the runtime of the context that prepared them, whose program fixes
    /// their layout, so they are kept per context and dropped when the context is.
    sets: parking_lot::RwLock<BTreeMap<SetKey, (WeakContext, PreparedSet)>>,
    /// Pipelines are kept per context and dropped when the context is, so pipelines that a
    /// replay makes for one frame do not accumulate in the terrain of a long-lived scene.
    pipelines: parking_lot::RwLock<BTreeMap<SetKey, (WeakContext, Arc<PreparedPipeline>)>>,
    mesh: parking_lot::RwLock<Option<GeometryDraw>>,
}

impl PreparedTerrain {
    /// Drops every pipeline and material set made against the layered source's copies, so that
    /// the copies can leave the census when they are released.
    pub(crate) fn clear(&self) {
        self.sets.write().clear();
        self.pipelines.write().clear();
    }
}

/// The geometry of the chunks of a streamed terrain, which holds their vertex and index buffers.
///
/// Whoever owns the chunks' residency owns this and keeps it to the chunks that are committed or
/// being drawn: a hold on a retired chunk's buffers is outside the streaming budget, which counts
/// that chunk until its frames complete.
#[derive(Debug, Default)]
pub(crate) struct ChunkGeometry {
    chunks: parking_lot::RwLock<
        BTreeMap<
            TerrainChunk,
            (
                worldrunner_render_gpu::census::Tracked<Buffer>,
                GeometryDraw,
            ),
        >,
    >,
}

/// How the pipelines read the chunk and instance buffers.
pub(crate) fn vertex_layout() -> VertexLayoutSpec {
    VertexLayoutSpec::new(vec![
        VertexBufferSpec {
            stride: VERTEX_STRIDE,
            step: wgpu::VertexStepMode::Vertex,
            attributes: vertex_attributes().to_vec(),
        },
        VertexBufferSpec {
            stride: DRAW_INSTANCE_STRIDE,
            step: wgpu::VertexStepMode::Instance,
            attributes: draw_instance_attributes().to_vec(),
        },
    ])
}

fn named(name: &str) -> EngineSemantic {
    EngineSemantic::named(name)
}

/// The resources each binding of a surface's material set is filled from.
fn imports(surface: Surface, resources: &Resources, pages: Option<&Pages>) -> ImportTable {
    let table = ImportTable::new()
        .with(Import::buffer(
            named(semantic::BLOCK),
            resources.uniform.resource(),
        ))
        .with(Import::buffer(
            named(semantic::PLANES),
            resources.planes.resource(),
        ));
    if let Some(pages) = pages {
        return table
            .with(Import::texture_array(
                named(semantic::PAGES),
                pages.texture.clone(),
                pages.view.clone(),
            ))
            .with(Import::buffer(
                named(semantic::PAGE_TABLE),
                pages.table.clone(),
            ));
    }
    let mut table = table.with(Import::texture(
        named(semantic::TYPE_GRID),
        resources.grid.resource(),
        resources.grid_view.clone(),
    ));
    let layered = resources.layered.read().clone();
    match layered.as_ref().filter(|_| surface.layered()) {
        Some(source) => layered_imports(&mut table, source),
        None => palette_imports(&mut table, resources),
    }
    table
}

/// The layered source's tables, arrays and samplers.
fn layered_imports(table: &mut ImportTable, source: &ResidentSource) {
    for (name, buffer) in [
        semantic::LAYERED_SOURCE,
        semantic::LAYERED_GRID,
        semantic::LAYERED_IMAGES,
    ]
    .into_iter()
    .zip(&source.buffers)
    {
        table.insert(Import::buffer(named(name), wgpu::Buffer::clone(buffer)));
    }
    // The source fills every array slot of the layout, repeating its last array's texture.
    for (index, view) in (0_u32..).zip(&source.views) {
        let texture = &source.textures[usize::try_from(index)
            .expect("slot index")
            .min(source.textures.len() - 1)];
        table.insert(Import::texture_array(
            named(&semantic::layered_array(index)),
            wgpu::Texture::clone(texture),
            view.clone(),
        ));
    }
    for (name, sampler) in [semantic::LAYERED_REPEAT, semantic::LAYERED_CLAMP]
        .into_iter()
        .zip(&source.samplers)
    {
        table.insert(Import::sampler(named(name), sampler.clone()));
    }
}

/// The palette arrays and their sampler.
fn palette_imports(table: &mut ImportTable, resources: &Resources) {
    for (name, (texture, view)) in [
        semantic::PALETTE_ALBEDO,
        semantic::PALETTE_NORMAL,
        semantic::PALETTE_ROUGH_METAL,
    ]
    .into_iter()
    .zip(&resources.palettes)
    {
        table.insert(Import::texture_array(
            named(name),
            texture.resource(),
            view.clone(),
        ));
    }
    table.insert(Import::sampler(
        named(semantic::SAMPLER),
        resources.sampler.clone(),
    ));
}

impl PreparedTerrain {
    /// The prepared pipeline for the request, made on first use and found in a map afterwards.
    ///
    /// # Errors
    /// Fails when the runtime refuses the program, the set or the pipeline.
    pub(crate) fn pipeline(
        &self,
        request: &Request<'_>,
    ) -> Result<Arc<PreparedPipeline>, ProgramError> {
        let key = (request.context.id(), request.surface, request.slot);
        if let Some((_, ready)) = self.pipelines.read().get(&key) {
            return Ok(ready.clone());
        }
        self.pipelines.write().retain(|_, (owner, _)| owner.alive());
        self.sets.write().retain(|_, (owner, _)| owner.alive());
        let context = request.context;
        let made = context.family().with(
            RuntimeTarget {
                device: context.device(),
                authority: request.authority,
            },
            |runtime| self.prepare(runtime, request),
        )?;
        let made = Arc::new(made);
        self.pipelines
            .write()
            .insert(key, (context.downgrade(), made.clone()));
        Ok(made)
    }

    fn prepare(
        &self,
        runtime: &mut ProgramRuntime,
        request: &Request<'_>,
    ) -> Result<PreparedPipeline, ProgramError> {
        let context = request.context;
        let program = context.program(runtime, request.surface)?;
        let mut sets = self.sets.write();
        let set_key = (context.id(), request.surface, request.slot);
        if let std::collections::btree_map::Entry::Vacant(vacant) = sets.entry(set_key) {
            vacant.insert((context.downgrade(), Self::set(runtime, &program, request)?));
        }
        let layout = vertex_layout();
        let state = context.state();
        let owners: [Keepalive; 1] = [request.resources.clone()];
        runtime.prepare_pipeline(
            &PipelineDraw {
                program: &program,
                state: &state,
                layout: &layout,
                bindings: &[],
                imports: &[],
                sets: &[&sets[&set_key].1],
                owners: &owners,
            },
            context.signature()?,
        )
    }

    fn set(
        runtime: &mut ProgramRuntime,
        program: &GraphicsProgram,
        request: &Request<'_>,
    ) -> Result<PreparedSet, ProgramError> {
        let pages = request.surface.pages().then(|| (request.pages)());
        let table = imports(request.surface, request.resources, pages.as_ref());
        let owners: [Keepalive; 1] = [request.resources.clone()];
        runtime.prepare_set(program, 1, &table, owners.to_vec())
    }

    /// Draws the one mesh of a terrain that is not streamed.
    pub(crate) fn draw_mesh<P: worldrunner_render_program::runtime::PassCommands>(
        &self,
        pass: &mut P,
        pipeline: &PreparedPipeline,
        vertices: &worldrunner_render_gpu::census::Tracked<Buffer>,
        indices: &worldrunner_render_gpu::census::Tracked<Buffer>,
        index_count: u32,
        instances: &worldrunner_render_gpu::census::Tracked<Buffer>,
    ) {
        let mut mesh = self.mesh.write();
        let geometry = mesh.get_or_insert_with(|| {
            GeometryDraw::new(
                &vertex_layout(),
                &[vertices.resource(), instances.resource()],
                &ImportedGeometry::Indexed(ImportedIndices {
                    buffer: indices.resource(),
                    format: wgpu::IndexFormat::Uint32,
                    first: 0,
                    count: index_count,
                    base_vertex: 0,
                }),
                0..1,
            )
            .expect("the terrain mesh fits its buffers")
        });
        pipeline
            .draw(pass, geometry)
            .expect("the mesh was made for the terrain's vertex layout");
    }
}

/// A chunk and where it sits in the shared instance buffer.
#[derive(Clone, Copy)]
pub(crate) struct ChunkRecord {
    pub chunk: TerrainChunk,
    /// The chunk's record in the instance buffer.
    pub record: u32,
}

impl ChunkGeometry {
    /// Makes the geometry of one chunk if it has none for these buffers: its record `record` of
    /// the shared instance buffer is selected by the instance range, so no slice of the buffer
    /// is bound. The streaming state calls this for the chunks it uploads, in the transaction
    /// that uploads them.
    pub(crate) fn prepare(
        &self,
        chunk: ChunkRecord,
        lod: &crate::draw::GpuLod,
        instances: &worldrunner_render_gpu::census::Tracked<Buffer>,
    ) {
        let ChunkRecord { chunk, record } = chunk;
        let crate::draw::GpuLod {
            vertices,
            indices,
            index_count,
            ..
        } = lod;
        let mut chunks = self.chunks.write();
        if chunks
            .get(&chunk)
            .is_some_and(|(known, _)| **known == **vertices)
        {
            return;
        }
        let geometry = GeometryDraw::new(
            &vertex_layout(),
            &[vertices.resource(), instances.resource()],
            &ImportedGeometry::Indexed(ImportedIndices {
                buffer: indices.resource(),
                format: wgpu::IndexFormat::Uint32,
                first: 0,
                count: *index_count,
                base_vertex: 0,
            }),
            record..record + 1,
        )
        .expect("a terrain chunk fits its buffers");
        chunks.insert(chunk, (vertices.clone(), geometry));
    }

    /// Draws one chunk through its prepared geometry, which a raw draw that no preparation
    /// preceded makes first.
    pub(crate) fn draw<P: worldrunner_render_program::runtime::PassCommands>(
        &self,
        pass: &mut P,
        pipeline: &PreparedPipeline,
        chunk: ChunkRecord,
        lod: &crate::draw::GpuLod,
        instances: &worldrunner_render_gpu::census::Tracked<Buffer>,
    ) {
        self.prepare(chunk, lod, instances);
        let chunks = self.chunks.read();
        pipeline
            .draw(pass, &chunks[&chunk.chunk].1)
            .expect("the chunk was made for the terrain's vertex layout");
    }

    /// Forgets the geometry of every chunk whose vertex buffer `keep` refuses.
    pub(crate) fn retain(
        &self,
        keep: impl Fn(&TerrainChunk, &worldrunner_render_gpu::census::Tracked<Buffer>) -> bool,
    ) {
        self.chunks
            .write()
            .retain(|chunk, (vertices, _)| keep(chunk, vertices));
    }
}
