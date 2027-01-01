#[cfg(test)]
mod test_hooks;
#[cfg(test)]
use std::ops::Index;
use std::ops::Range;
#[cfg(test)]
pub(super) use test_hooks::FixedSink;

use wgpu::{BindGroup, Buffer};
#[cfg(test)]
use wgpu::{RenderPass, RenderPipeline};
use worldrunner_render_program::runtime::PassCommands;

use crate::object::layout::GeometryLayout;
use crate::object::prepared::declared::DeclaredSelector;

use super::{
    DrawnObjects, FRAME_GROUP, FrameUniform, ObjectDraws, SceneGpu, SelectionPublication,
    selection_reuse::{self, ShadowCascade},
    visibility::{SelectedRange, Selection},
};
#[cfg(test)]
use crate::upload::MATERIAL_GROUP;

/// What identifies the pipeline a draw binds.
#[derive(Debug, PartialEq)]
struct BoundPipeline {
    index: usize,
    /// The vertex layout of the geometry it draws.
    geometry: GeometryLayout,
    /// The format and selector of a declared draw.
    declared: Option<(u16, DeclaredSelector)>,
}

/// Render state the current selection's draws have already set. wgpu validates and encodes
/// every state call again, including a pipeline change to the pipeline already bound, so
/// repeats are skipped. A pipeline change can invalidate the bound material group, so a
/// material is only reused under the pipeline it was bound with. A pipeline is the pipeline
/// index together with the vertex layout of the geometry it draws: the same index prepares a
/// different pipeline for a rigid level and for a skinned one.
#[derive(Debug, Default)]
pub(super) struct BoundState {
    pipeline: Option<BoundPipeline>,
    material: Option<usize>,
}

impl BoundState {
    /// Records that `pipeline` for `geometry` and `material` are bound and returns which of
    /// them must be set.
    pub(super) fn bind(
        &mut self,
        pipeline: usize,
        geometry: GeometryLayout,
        material: usize,
    ) -> (bool, bool) {
        self.bind_declared(pipeline, geometry, None, material)
    }

    /// [`Self::bind`] for a draw that may read a game-declared format, whose pipeline is the
    /// game program's and not the engine's of the same index.
    pub(super) fn bind_declared(
        &mut self,
        pipeline: usize,
        geometry: GeometryLayout,
        declared: Option<(u16, DeclaredSelector)>,
        material: usize,
    ) -> (bool, bool) {
        let bound = Some(BoundPipeline {
            index: pipeline,
            geometry,
            declared,
        });
        let set_pipeline = self.pipeline != bound;
        if set_pipeline {
            self.pipeline = bound;
            self.material = None;
        }
        let set_material = self.material != Some(material);
        self.material = Some(material);
        (set_pipeline, set_material)
    }
}

/// One indexed draw of a selected range: the pipeline and material of a material slot, the
/// indices it draws and the instances it draws them for.
#[derive(Clone, Debug)]
pub(super) struct Draw {
    pub pipeline: usize,
    pub material: usize,
    /// The vertex format of the level the draw reads, which selects the program and layout.
    pub geometry: GeometryLayout,
    /// The game-declared format of the level, whose program the game supplies, with its unpack
    /// slot, or `None` for an engine format.
    pub declared: Option<super::mesh_arena::DeclaredDraw>,
    /// The level of the mesh the draw reads, one below the selected level for its complement.
    pub level: usize,
    /// The indices of the draw in the index buffer the walk named, which may hold other levels.
    pub indices: Range<u32>,
    /// The vertex a level's indices count from in the vertex buffer the walk named.
    pub base_vertex: i32,
    pub instances: Range<u32>,
    /// Whether no instance of the draw has a fragment that a coverage or fade test drops, so a
    /// caster of it needs no fragment stage.
    pub whole: bool,
}

impl Draw {
    pub(super) fn uses_depth_only_pipeline(&self) -> bool {
        self.whole && self.declared.is_none()
    }
}

/// Where the draws of a selection go. The walk over a selection says which buffers a draw reads
/// and in what order, and a sink decides how they reach the pass: the test-only `FixedSink` sets
/// each buffer as it is named, and the runtime sink draws a geometry over them.
pub(super) trait DrawSink {
    /// The instance buffer of the draws that follow, the previous-instance buffer when the
    /// batch has one, and the skin stream when the batch's mesh is skinned.
    fn instances(&mut self, current: &Buffer, previous: Option<&Buffer>, skin: Option<&Buffer>);
    /// The vertex buffer of the level the next draws read.
    fn vertices(&mut self, vertices: &Buffer);
    /// The index buffer of the level the next draws read.
    fn indices(&mut self, indices: &Buffer);
    fn draw(&mut self, draw: Draw);
    /// The argument buffer and argument records of the compacted groups that follow. A sink
    /// that records the groups from these draws one indirect draw per record; the default
    /// keeps the direct draws.
    fn indirect(
        &mut self,
        _buffer: &Buffer,
        _records: &[(SelectedRange, Range<u32>, super::compaction::IndirectArgs)],
    ) {
    }
    fn accepts(&self, _material: usize) -> bool {
        true
    }
    /// Whether the sink draws levels of game-declared format `format`, with the game's program.
    fn draws_declared(&self, _format: u16) -> bool {
        false
    }
    /// Whether the sink draws levels in the engine's own formats; an engine G-buffer does not.
    fn draws_engine(&self) -> bool {
        true
    }
}

/// A view's selected objects and the frame they were selected for.
pub(super) struct ObjectView {
    pub(super) frame: FrameUniform,
    pub(super) published: std::sync::Arc<parking_lot::RwLock<std::sync::Arc<Selection>>>,
    pub(super) selection: std::sync::Arc<Selection>,
}

impl ObjectView {
    /// The recorded draws and the selection to publish with them, which go to the caller: it
    /// knows the pass.
    pub(super) fn drawn(self, objects: ObjectDraws, groups: super::DrawCount) -> DrawnObjects {
        DrawnObjects {
            selection: SelectionPublication {
                destination: self.published,
                selection: self.selection,
            },
            objects,
            groups,
        }
    }
}

impl SceneGpu {
    /// Selects the view's objects and binds the frame group, which both ways of recording them
    /// do before the first draw.
    pub(super) fn begin_objects<P: PassCommands + ?Sized>(
        &self,
        pass: &mut P,
        frame_group: &BindGroup,
        cascade: Option<ShadowCascade>,
    ) -> ObjectView {
        let owner = worldrunner_render_gpu::submission::Publications::current();
        assert!(
            self.instances.ready_for(owner.as_ref()),
            "flush instance updates before drawing"
        );
        let frame = self.drawing_uniform();
        let published = self.views[selection_reuse::view_index(cascade)]
            .published
            .clone();
        let selection = self.select_objects(cascade, &frame);
        pass.set_bind_group(FRAME_GROUP, frame_group, &[]);
        ObjectView {
            frame,
            published,
            selection,
        }
    }

    pub(super) fn record_lod_range<const FILTER_ALPHA: bool>(
        &self,
        sink: &mut impl DrawSink,
        range: &SelectedRange,
        drawn: &mut ObjectDraws,
    ) {
        let batch = &self.instances.batches[&range.key];
        sink.instances(
            batch.buffer.as_deref().expect("flushed instance buffer"),
            batch.previous.as_deref(),
            batch
                .skin
                .as_ref()
                .map(|stream| stream.buffer.as_deref().expect("flushed skin buffer")),
        );
        self.record_lod_draws::<FILTER_ALPHA>(sink, range, drawn);
    }

    /// Draws the instances `range.slots` of the buffer the sink already holds as the instances,
    /// counting each draw in `drawn`.
    pub(super) fn record_lod_draws<const FILTER_ALPHA: bool>(
        &self,
        sink: &mut impl DrawSink,
        range: &SelectedRange,
        drawn: &mut ObjectDraws,
    ) {
        let (_, mesh, _) = range.key;
        let lod = &self.meshes[mesh].lods[range.lod];
        // A level in a game-declared format draws only with the game's program, in the passes
        // that have one; no engine program reads its vertices.
        let sink_draws = match lod.declared {
            Some(declared) => sink.draws_declared(declared.format),
            None => sink.draws_engine(),
        };
        if !sink_draws {
            return;
        }
        sink.vertices(lod.vertices.buffer());
        self.record_lod_slots::<FILTER_ALPHA>(
            sink,
            range,
            range.lod,
            lod.vertices.base_vertex(),
            drawn,
        );
        if let Some(vertices) = &lod.transition {
            sink.vertices(vertices.buffer());
            // The complement belongs to the preceding level, including its materials.
            self.record_lod_slots::<FILTER_ALPHA>(
                sink,
                range,
                range.lod - 1,
                vertices.base_vertex(),
                drawn,
            );
        }
    }

    /// Whether no instance of a draw of `material` at `level` for the batch of `range` has a
    /// fragment that the fragment stage's coverage or fade test drops:
    ///
    /// * the level's card keeps every fragment, or it has none. The complement of the preceding
    ///   level, drawn at `level` below the selected one, is the inverse of the card mask and
    ///   keeps the part the card drops, so it is never whole;
    /// * no placement of the batch has a fade band, which fades by distance;
    /// * the material has no band of its own and does not drop the fragments of a threshold at
    ///   full opacity.
    fn whole_draw(&self, range: &SelectedRange, level: usize, material: usize) -> bool {
        let (_, mesh, _) = range.key;
        let fade = self.instances.fades[material];
        level == range.lod
            && self.meshes[mesh].lods[level].card_whole
            && !self.instances.batches[&range.key].has_fade_band()
            && !fade.has_band()
            && !fade.drops_at_full_opacity()
    }

    fn record_lod_slots<const FILTER_ALPHA: bool>(
        &self,
        sink: &mut impl DrawSink,
        range: &SelectedRange,
        level: usize,
        base_vertex: i32,
        drawn: &mut ObjectDraws,
    ) {
        let instances = u64::from(range.slots.end - range.slots.start);
        let (pipeline, mesh, material) = range.key;
        let lod = &self.meshes[mesh].lods[level];
        sink.indices(lod.indices.buffer());
        let first = lod.indices.first();
        if let Some(slots) = &self.mesh_selection[mesh].material_slots[level] {
            for slot in slots {
                let material = slot.material().raw() as usize;
                if FILTER_ALPHA && !sink.accepts(material) {
                    continue;
                }
                sink.draw(Draw {
                    pipeline: crate::pipeline::with_winding(
                        self.instances.pipelines[material],
                        crate::pipeline::mirrored(pipeline),
                    ),
                    material,
                    geometry: lod.layout,
                    declared: lod.declared,
                    level,
                    indices: slot_indices(first, slot),
                    base_vertex,
                    instances: range.slots.clone(),
                    whole: self.whole_draw(range, level, material),
                });
                drawn.draw(self.resource_counters.impostors[material], instances);
            }
        } else if !FILTER_ALPHA || sink.accepts(material) {
            sink.draw(Draw {
                pipeline,
                material,
                geometry: lod.layout,
                declared: lod.declared,
                level,
                indices: first..first + lod.index_count,
                base_vertex,
                instances: range.slots.clone(),
                whole: self.whole_draw(range, level, material),
            });
            drawn.draw(self.resource_counters.impostors[material], instances);
        }
    }
}

pub(super) fn slot_indices(
    first: u32,
    slot: &worldrunner_render_plan::SceneLodMaterialSlot,
) -> Range<u32> {
    first + slot.indices().start..first + slot.indices().end
}
