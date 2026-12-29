//! Cached draws of streamed terrain chunks owned by the current frame's scene.
use super::external::GameExternalSet;
use super::pass_target::PassTarget;
use super::prepared_draw::{
    ExternalTextureCheck, ReadyDraw, check_depth_write, check_external_layout,
    check_external_textures, refusal, validate_reading,
};
use super::resources::GameResources;
use super::source::RecordedPass;
use crate::draw::{TerrainChunkBuffers, TerrainChunkDraw};
use crate::wgpu;
use std::collections::HashMap;
use std::sync::Arc;
use worldrunner_render_post::{FrameError, PassEntry, PrepareContext, ResourceRef};
use worldrunner_render_program::binding::EngineSemantic;
use worldrunner_render_program::runtime::{
    ExternalSet, GraphicsProgram, Import, ImportedDraw, ImportedGeometry, ImportedIndices,
    ImportedVertexInput, PreparedProgramDraw,
};
use worldrunner_render_program::state::RenderState;

#[cfg(test)]
#[path = "chunk_draws/tests.rs"]
mod tests;

/// Prepared draws for the chunks lent to one frame, retaining geometry while inputs change.
pub struct GameChunkDraws {
    name: &'static str,
    resources: GameResources,
    program: GraphicsProgram,
    attributes: Vec<wgpu::VertexAttribute>,
    external: GameExternalSet,
    reads: Vec<(EngineSemantic, ResourceRef)>,
    cached_target: Option<(PassTarget, RenderState)>,
    kept: ChunkCache,
}

/// Prepared draws by the chunk buffers they bind. Buffers hash by identity, which mapping them
/// does not change.
#[derive(Default)]
struct ChunkCache {
    draws: HashMap<TerrainChunkBuffers, Arc<PreparedProgramDraw>>,
}

struct ChunkPrepare<'a, 'context> {
    context: &'a PrepareContext<'context>,
    entry: PassEntry,
    state: &'a RenderState,
    target: &'a PassTarget,
    group: &'a worldrunner_render_program::runtime::ExternalGroup,
    retained: bool,
}

enum ChunkWork {
    Cached {
        buffers: TerrainChunkBuffers,
        draw: Arc<PreparedProgramDraw>,
    },
    Miss {
        buffers: TerrainChunkBuffers,
        vertices: ImportedVertexInput,
        geometry: ImportedGeometry,
    },
}

impl GameChunkDraws {
    /// Creates chunk draws with one external set and the attributes read from each chunk vertex.
    ///
    /// # Errors
    /// Refuses an external layout that differs from the program and attributes outside the
    /// renderer's fixed terrain vertex stride.
    pub fn new(
        name: &'static str,
        resources: GameResources,
        program: GraphicsProgram,
        attributes: Vec<wgpu::VertexAttribute>,
        layout: ExternalSet,
        base_imports: Vec<Import>,
    ) -> Result<Self, FrameError> {
        check_external_layout(name, &program, &layout)?;
        if attributes.iter().any(|attribute| {
            attribute
                .offset
                .checked_add(attribute.format.size())
                .is_none_or(|end| end > crate::geometry::VERTEX_STRIDE)
        }) {
            return Err(FrameError::FeaturePreparation {
                feature: name,
                reason: "a chunk vertex attribute extends past the terrain vertex stride".into(),
            });
        }
        Ok(Self {
            name,
            resources,
            program,
            attributes,
            external: GameExternalSet::new(layout, base_imports),
            reads: Vec::new(),
            cached_target: None,
            kept: ChunkCache::default(),
        })
    }

    /// Maps sampled frame or target textures to the resources the pass declares.
    ///
    /// # Errors
    /// Refuses a missing semantic, a non-texture binding, or a repeated read layer.
    pub fn reading(
        mut self,
        reads: Vec<(EngineSemantic, ResourceRef)>,
    ) -> Result<Self, FrameError> {
        validate_reading(self.name, &self.external, &reads)?;
        self.reads = reads;
        Ok(self)
    }

    /// Prepares one draw per lent chunk in order, retaining matching geometry for this target/state.
    /// Empty input clears retained draws without inspecting imports.
    ///
    /// # Errors
    /// Invalid targets, imports or geometry leave the last successful draws intact.
    pub fn prepare(
        &mut self,
        context: &PrepareContext<'_>,
        entry: PassEntry,
        state: &RenderState,
        imports: &[Import],
        chunks: &[TerrainChunkDraw],
    ) -> Result<Vec<ReadyDraw>, FrameError> {
        if chunks.is_empty() {
            self.kept.draws.clear();
            self.cached_target = None;
            return Ok(Vec::new());
        }
        let target = PassTarget::of(context, entry)?;
        check_depth_write(self.name, &target, state)?;
        check_external_textures(
            &ExternalTextureCheck {
                name: self.name,
                context,
                entry,
                binds: &self.reads,
                external: &self.external,
                resources: &self.resources,
                writes_depth: target.writes_depth(),
            },
            imports,
        )?;
        let retained = self
            .cached_target
            .as_ref()
            .filter(|(known, known_state)| known == &target && known_state == state)
            .map(|_| &self.kept.draws);
        // Join before resolving groups or preparing programs: either can write the runtime.
        let indexed = prepare_chunk_work(chunks, retained, &self.attributes);
        let group = self
            .external
            .resolve(&self.resources, imports)
            .map_err(|error| refusal(self.name, entry, &error.to_string()))?;
        self.finish_chunks(
            ChunkPrepare {
                context,
                entry,
                state,
                target: &target,
                group: &group,
                retained: retained.is_some(),
            },
            indexed,
        )
    }

    /// Receives the original raster records for the segment that prepared these chunks.
    /// Forward the complete slice even when this entry recorded zero draws.
    pub fn finish(&mut self, context: &PrepareContext<'_>, recorded: &[RecordedPass]) {
        let _ = (context, recorded);
    }

    fn finish_chunks(
        &mut self,
        input: ChunkPrepare<'_, '_>,
        indexed: Vec<ChunkWork>,
    ) -> Result<Vec<ReadyDraw>, FrameError> {
        let ChunkPrepare {
            context,
            entry,
            state,
            target,
            group,
            retained,
        } = input;
        let mut ready = Vec::with_capacity(indexed.len());
        let mut next = ChunkCache::default();
        for work in indexed {
            let (buffers, draw) = match work {
                ChunkWork::Cached { buffers, draw } => (buffers, draw),
                ChunkWork::Miss {
                    buffers,
                    vertices,
                    geometry,
                } => {
                    let draw = if let Some(draw) = next.draws.get(&buffers) {
                        Arc::clone(draw)
                    } else {
                        Arc::new(self.prepare_chunk(target, state, vertices, geometry)?)
                    };
                    (buffers, draw)
                }
            };
            ready.push(ReadyDraw {
                entry,
                frame: context.frame_id(),
                store: self.resources.id(),
                draw: Arc::clone(&draw),
                group: group.clone(),
            });
            next.draws.insert(buffers, draw);
        }
        if !retained {
            self.cached_target = Some((target.clone(), state.clone()));
        }
        self.kept = next;
        Ok(ready)
    }

    fn prepare_chunk(
        &self,
        target: &PassTarget,
        state: &RenderState,
        vertices: ImportedVertexInput,
        geometry: ImportedGeometry,
    ) -> Result<PreparedProgramDraw, FrameError> {
        let signature = target
            .signature()
            .map_err(|error| refusal(self.name, target.entry(), &error.to_string()))?;
        let draw = self
            .resources
            .runtime()
            .prepare_imported_draw(
                &ImportedDraw {
                    program: &self.program,
                    state,
                    vertex_inputs: std::slice::from_ref(&vertices),
                    bindings: &[],
                    imports: &[],
                    sets: &[],
                    topology: wgpu::PrimitiveTopology::TriangleList,
                    geometry: &geometry,
                    instances: 0..1,
                    owners: &[],
                },
                signature,
            )
            .map_err(|error| refusal(self.name, target.entry(), &error.to_string()))?;
        target.admit(self.name, &draw)?;
        Ok(draw)
    }
}

fn prepare_chunk_work(
    chunks: &[TerrainChunkDraw],
    retained: Option<&HashMap<TerrainChunkBuffers, Arc<PreparedProgramDraw>>>,
    attributes: &[wgpu::VertexAttribute],
) -> Vec<ChunkWork> {
    prepare_indexed(chunks, |_, chunk| {
        let buffers = chunk.buffers().clone();
        if let Some(draw) = retained.and_then(|draws| draws.get(&buffers)) {
            return ChunkWork::Cached {
                buffers,
                draw: Arc::clone(draw),
            };
        }
        ChunkWork::Miss {
            vertices: ImportedVertexInput {
                buffer: buffers.vertices.clone(),
                stride: crate::geometry::VERTEX_STRIDE,
                step: wgpu::VertexStepMode::Vertex,
                attributes: attributes.to_vec(),
            },
            geometry: ImportedGeometry::Indexed(ImportedIndices {
                buffer: buffers.indices.clone(),
                format: wgpu::IndexFormat::Uint32,
                first: 0,
                count: buffers.index_count,
                base_vertex: 0,
            }),
            buffers,
        }
    })
}

fn prepare_indexed<T: Sync, R: Send>(
    items: &[T],
    prepare: impl Fn(usize, &T) -> R + Sync,
) -> Vec<R> {
    let jobs = worldrunner_jobs::JobSystem::shared();
    jobs.run_indexed(items.len(), jobs.threads(), |index| {
        prepare(index, &items[index])
    })
}
