//! What an overlay pass holds, so each quad group records only the set calls that change it.
//!
//! A pass starts holding nothing known. Handles compare by identity, so a group that shares its
//! pipeline, scissor, bind groups or vertex buffers with the previous group records no call for
//! them.

use super::RenderPass;
#[cfg(all(test, feature = "test-support"))]
use super::overlay_indexed::{SetKind, record_set, repeats_are_kept};
use wgpu::{BindGroup, Buffer, RenderPipeline};

#[derive(Default)]
pub(super) struct OverlayPassState {
    pipeline: Option<RenderPipeline>,
    scissor: Option<[u32; 4]>,
    bind_groups: [Option<BindGroup>; 4],
    vertex_buffers: [Option<Buffer>; 4],
}

/// Whether to skip a call whose value the pass already holds. Tests can keep every call to draw
/// the frame the repeats would draw.
fn skip(held: bool) -> bool {
    #[cfg(all(test, feature = "test-support"))]
    return held && !repeats_are_kept();
    #[cfg(not(all(test, feature = "test-support")))]
    held
}

impl OverlayPassState {
    pub(super) fn set_scissor(
        &mut self,
        pass: &mut RenderPass<'_>,
        [x, y, width, height]: [u32; 4],
    ) {
        if skip(self.scissor == Some([x, y, width, height])) {
            return;
        }
        #[cfg(all(test, feature = "test-support"))]
        record_set(SetKind::Scissor);
        pass.set_scissor_rect(x, y, width, height);
        self.scissor = Some([x, y, width, height]);
    }

    /// A pipeline switch invalidates every cached bind group. Keep the
    /// ordinary and depth-tested overlay layouts aligned for their shared groups.
    pub(super) fn set_pipeline(
        &mut self,
        pass: &mut RenderPass<'_>,
        pipeline: &RenderPipeline,
    ) {
        if skip(self.pipeline.as_ref() == Some(pipeline)) {
            return;
        }
        #[cfg(all(test, feature = "test-support"))]
        record_set(SetKind::Pipeline);
        pass.set_pipeline(pipeline);
        self.bind_groups = std::array::from_fn(|_| None);
        self.pipeline = Some(pipeline.clone());
    }

    pub(super) fn set_bind_group(
        &mut self,
        pass: &mut RenderPass<'_>,
        index: u32,
        group: &BindGroup,
    ) {
        let held = &mut self.bind_groups[index as usize];
        if skip(held.as_ref() == Some(group)) {
            return;
        }
        #[cfg(all(test, feature = "test-support"))]
        record_set(SetKind::BindGroup(index));
        pass.set_bind_group(index, group, &[]);
        *held = Some(group.clone());
    }

    /// Binds the whole of `buffer` to `slot`.
    pub(super) fn set_vertex_buffer(
        &mut self,
        pass: &mut RenderPass<'_>,
        slot: u32,
        buffer: &Buffer,
    ) {
        let held = &mut self.vertex_buffers[slot as usize];
        if skip(held.as_ref() == Some(buffer)) {
            return;
        }
        #[cfg(all(test, feature = "test-support"))]
        record_set(SetKind::VertexBuffer(slot));
        pass.set_vertex_buffer(slot, buffer.slice(..));
        *held = Some(buffer.clone());
    }
}
