//! What a render pass holds, so a draw records only the set calls that change it.
//!
//! A pass starts holding nothing known. After `execute_bundles` wgpu clears the pipeline, bind
//! groups and vertex and index buffers; the viewport, scissor and stencil reference persist.

use std::ops::Range;

use super::{BufferView, IndexBinding, encode_stats};

type Slice = (wgpu::Buffer, Range<u64>);

#[derive(Default)]
pub(super) struct PassState {
    full: bool,
    pipeline: Option<wgpu::RenderPipeline>,
    groups: Vec<Option<(wgpu::BindGroup, Vec<u32>)>>,
    vertices: Vec<Option<Slice>>,
    index: Option<(Slice, wgpu::IndexFormat)>,
    stencil_reference: Option<u32>,
    viewport: Option<[f32; 4]>,
    scissor: Option<[u32; 4]>,
}

/// Counts one set call and returns whether to record it.
fn count(skip: bool) -> bool {
    encode_stats::add_set(skip);
    !skip
}

impl PassState {
    pub(super) fn new() -> Self {
        Self {
            full: encode_stats::full_state(),
            ..Self::default()
        }
    }

    /// Forgets everything: something recorded into the pass without telling this state.
    pub(super) fn forget_all(&mut self) {
        self.forget_bundled();
        self.stencil_reference = None;
        self.viewport = None;
        self.scissor = None;
    }

    /// Forgets what executing a render bundle clears.
    pub(super) fn forget_bundled(&mut self) {
        self.pipeline = None;
        self.groups.clear();
        self.vertices.clear();
        self.index = None;
    }

    pub(super) fn set_pipeline(
        &mut self,
        pass: &mut wgpu::RenderPass<'_>,
        pipeline: &wgpu::RenderPipeline,
    ) {
        if count(!self.full && self.pipeline.as_ref() == Some(pipeline)) {
            pass.set_pipeline(pipeline);
            self.pipeline = Some(pipeline.clone());
        }
    }

    pub(super) fn set_bind_group(
        &mut self,
        pass: &mut wgpu::RenderPass<'_>,
        index: u32,
        group: &wgpu::BindGroup,
        offsets: &[u32],
    ) {
        let at = index as usize;
        let held = self
            .groups
            .get(at)
            .and_then(Option::as_ref)
            .is_some_and(|(held, held_offsets)| held == group && held_offsets == offsets);
        if count(!self.full && held) {
            pass.set_bind_group(index, group, offsets);
            if self.groups.len() <= at {
                self.groups.resize(at + 1, None);
            }
            self.groups[at] = Some((group.clone(), offsets.to_vec()));
        }
    }

    pub(super) fn set_vertex_buffer(
        &mut self,
        pass: &mut wgpu::RenderPass<'_>,
        slot: u32,
        view: &BufferView,
    ) {
        let at = slot as usize;
        let held = self
            .vertices
            .get(at)
            .and_then(Option::as_ref)
            .is_some_and(|(buffer, range)| *buffer == view.buffer && *range == view.range);
        if count(!self.full && held) {
            pass.set_vertex_buffer(slot, view.buffer.slice(view.range.clone()));
            if self.vertices.len() <= at {
                self.vertices.resize(at + 1, None);
            }
            self.vertices[at] = Some((view.buffer.clone(), view.range.clone()));
        }
    }

    pub(super) fn set_index_buffer(
        &mut self,
        pass: &mut wgpu::RenderPass<'_>,
        index: &IndexBinding,
    ) {
        let held = self
            .index
            .as_ref()
            .is_some_and(|((buffer, range), format)| {
                *buffer == index.view.buffer
                    && *range == index.view.range
                    && *format == index.format
            });
        if count(!self.full && held) {
            pass.set_index_buffer(
                index.view.buffer.slice(index.view.range.clone()),
                index.format,
            );
            self.index = Some((
                (index.view.buffer.clone(), index.view.range.clone()),
                index.format,
            ));
        }
    }

    pub(super) fn set_stencil_reference(
        &mut self,
        pass: &mut wgpu::RenderPass<'_>,
        reference: u32,
    ) {
        if count(!self.full && self.stencil_reference == Some(reference)) {
            pass.set_stencil_reference(reference);
            self.stencil_reference = Some(reference);
        }
    }

    pub(super) fn set_viewport(&mut self, pass: &mut wgpu::RenderPass<'_>, rect: [f32; 4]) {
        if count(!self.full && self.viewport == Some(rect)) {
            let [x, y, width, height] = rect;
            pass.set_viewport(x, y, width, height, 0.0, 1.0);
            self.viewport = Some(rect);
        }
    }

    pub(super) fn set_scissor(&mut self, pass: &mut wgpu::RenderPass<'_>, rect: [u32; 4]) {
        if count(!self.full && self.scissor == Some(rect)) {
            let [x, y, width, height] = rect;
            pass.set_scissor_rect(x, y, width, height);
            self.scissor = Some(rect);
        }
    }
}
