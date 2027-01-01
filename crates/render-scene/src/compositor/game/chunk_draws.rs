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
use worldrunner_render_gpu::submission::{Publications, TransactionStatus};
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
    submitted: ChunkList,
    candidate: Option<ChunkCandidate>,
}

/// Prepared draws by the chunk buffers they bind. Buffers hash by identity, which mapping them
/// does not change.
#[derive(Default)]
struct ChunkCache {
    draws: HashMap<TerrainChunkBuffers, Arc<PreparedProgramDraw>>,
}

struct TargetState {
    target: PassTarget,
    state: RenderState,
}

#[derive(Default)]
struct ChunkList {
    target: Option<Arc<TargetState>>,
    kept: ChunkCache,
}

struct ChunkCandidate {
    owner: Publications,
    entry: PassEntry,
    chunks: ChunkList,
    confirmed: bool,
}

struct ChunkPrepare<'a, 'context> {
    context: &'a PrepareContext<'context>,
    entry: PassEntry,
    state: &'a RenderState,
    target: &'a PassTarget,
    group: &'a worldrunner_render_program::runtime::ExternalGroup,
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
            submitted: ChunkList::default(),
            candidate: None,
        })
    }

    /// Maps sampled frame or target textures to the resources the pass declares. The current
    /// frame's lent stock shadow texture, and a lent snapshot the pass declares reading, may remain
    /// unmapped. Other frame and target textures must be mapped, and writable attachment aliases
    /// are refused.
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

    /// Prepares one draw per lent chunk in order and stages its geometry for submission.
    /// Empty input stages an empty cache without inspecting imports.
    ///
    /// # Errors
    /// Invalid targets, imports or geometry leave submitted draws intact.
    pub fn prepare(
        &mut self,
        context: &PrepareContext<'_>,
        entry: PassEntry,
        state: &RenderState,
        imports: &[Import],
        chunks: &[TerrainChunkDraw],
    ) -> Result<Vec<ReadyDraw>, FrameError> {
        self.settle_candidate();
        if chunks.is_empty() {
            self.candidate = Some(ChunkCandidate {
                owner: context.publications(),
                entry,
                chunks: ChunkList::default(),
                confirmed: false,
            });
            return Ok(Vec::new());
        }
        let target = self.checked_target(context, entry, state, imports)?;
        let shared = self
            .submitted
            .target
            .as_ref()
            .filter(|key| key.target == target && key.state == *state)
            .cloned();
        let retained = shared.as_ref().map(|_| &self.submitted.kept.draws);
        // Join before resolving groups or preparing programs: either can write the runtime.
        let indexed = prepare_chunk_work(chunks, retained, &self.attributes);
        let group = self
            .external
            .resolve(&self.resources, imports)
            .map_err(|error| refusal(self.name, entry, &error.to_string()))?;
        let (ready, kept) = self.finish_chunks(
            &ChunkPrepare {
                context,
                entry,
                state,
                target: &target,
                group: &group,
            },
            indexed,
        )?;
        self.candidate = Some(ChunkCandidate {
            owner: context.publications(),
            entry,
            chunks: ChunkList {
                target: Some(shared.unwrap_or_else(|| {
                    Arc::new(TargetState {
                        target,
                        state: state.clone(),
                    })
                })),
                kept,
            },
            confirmed: false,
        });
        Ok(ready)
    }

    /// Confirms the prepared entry in its own segment. Releasing all chunks requires an
    /// explicit zero-draw record. The next prepare checks that the segment was submitted.
    /// Forward the complete slice from the segment that prepared these chunks.
    pub fn finish(&mut self, context: &PrepareContext<'_>, recorded: &[RecordedPass]) {
        let owner = context.publications();
        if let Some(candidate) = &mut self.candidate
            && candidate.owner.same_transaction(&owner)
            && owner.status() == TransactionStatus::Preparing
            && recorded.iter().any(|pass| {
                pass.entry == candidate.entry
                    && (pass.draws == 0) == candidate.chunks.kept.draws.is_empty()
            })
        {
            candidate.confirmed = true;
        }
    }

    fn checked_target(
        &self,
        context: &PrepareContext<'_>,
        entry: PassEntry,
        state: &RenderState,
        imports: &[Import],
    ) -> Result<PassTarget, FrameError> {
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
        Ok(target)
    }

    // Recording can fail before finish even if the encoder is later submitted.
    fn settle_candidate(&mut self) {
        let Some(candidate) = self.candidate.take() else {
            return;
        };
        if candidate.confirmed && candidate.owner.status() == TransactionStatus::Submitted {
            self.submitted = candidate.chunks;
        }
    }

    fn finish_chunks(
        &self,
        input: &ChunkPrepare<'_, '_>,
        indexed: Vec<ChunkWork>,
    ) -> Result<(Vec<ReadyDraw>, ChunkCache), FrameError> {
        let ChunkPrepare {
            context,
            entry,
            state,
            target,
            group,
        } = *input;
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
                        Arc::new(self.prepare_chunk(target, state, &vertices, &geometry)?)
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
        Ok((ready, next))
    }

    fn prepare_chunk(
        &self,
        target: &PassTarget,
        state: &RenderState,
        vertices: &ImportedVertexInput,
        geometry: &ImportedGeometry,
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
                    vertex_inputs: std::slice::from_ref(vertices),
                    bindings: &[],
                    imports: &[],
                    sets: &[],
                    topology: wgpu::PrimitiveTopology::TriangleList,
                    geometry,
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
