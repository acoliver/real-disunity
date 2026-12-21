//! The renderers a camera render draws, as the world fixed them when the script called it.

use std::collections::BTreeSet;
use std::sync::Arc;

use worldrunner_render_program::ids::RendererId;

use super::frame::{Mapper, RendererSkip};

/// A set of renderers, with the index the snapshot lists it under so that records which share a
/// set share a camera of the frame.
#[derive(Clone)]
pub(super) struct RendererSet {
    pub(super) id: u32,
    pub(super) renderers: Arc<BTreeSet<RendererId>>,
}

impl Mapper<'_> {
    /// The set of the camera render at `record` of the snapshot's work, when the world fixed one.
    /// A renderer's id is the one `Mapper::renderer_id` names for its index in the snapshot's renderers.
    pub(super) fn record_set(&mut self, record: usize) -> Option<RendererSet> {
        let id = *self
            .snapshot
            .record_sets
            .get(&u32::try_from(record).ok()?)?;
        let listed = self.snapshot.renderer_sets.get(usize::try_from(id).ok()?)?;
        let ids = &self.storage.renderer_ids;
        let renderers = self.sets.entry(id).or_insert_with(|| {
            Arc::new(
                listed
                    .iter()
                    .filter_map(|index| ids.get(usize::try_from(*index).ok()?))
                    .collect(),
            )
        });
        Some(RendererSet {
            id,
            renderers: Arc::clone(renderers),
        })
    }
}

impl Mapper<'_> {
    /// Counts the skinned renderers the world left out of every set because their skins name no
    /// root bone to place them. The snapshot gives each once for the frame.
    pub(super) fn omitted_renderers(&mut self) {
        let clips = self.snapshot.canvas_unsupported_clips as usize;
        if clips > 0 {
            self.report
                .census
                .insert("canvas: unsupported relative _ClipRect".into(), clips);
        }
        let count = self.snapshot.skinned_not_drawn as usize;
        if count > 0 {
            *self
                .report
                .renderers_skipped
                .entry(RendererSkip::SkinnedNotDrawn)
                .or_default() += count;
        }
    }
}
