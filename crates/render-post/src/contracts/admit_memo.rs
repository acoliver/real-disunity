//! What a draw operation was last admitted against, kept on the recording its clones share.
//!
//! A replayed draw list admits the same stored operation every update. Its operation-local
//! checks (attachments, in-pass texture hazards, buffer overlap, packet coverage, buffer scopes)
//! read only the operation and the resources it names, so they hold again when the operation is
//! unchanged, the device is the same and every view names the same allocation, backing, range,
//! version and frame lease owner. The checks that read live registry state (view and buffer
//! freshness, lease expiry) and the version cells run on every admission regardless.
use super::{
    BufferUse, CheckedBindings, CheckedDraw, CheckedView, ColorAttachment, DepthAttachment,
    RasterPass, ResourceUse, TypedOperation, TypedWork,
};
use std::sync::Arc;

/// A copy of the parts of a draw operation that its operation-local checks read.
pub(super) struct Admitted {
    device: wgpu::Device,
    operation: super::RasterId,
    textures: Vec<ResourceUse>,
    buffers: Vec<BufferUse>,
    pass: RasterPass,
    draws: Vec<CheckedDraw>,
}

impl Admitted {
    /// `None` unless `operation` is draw work.
    pub(super) fn of(device: &wgpu::Device, operation: &TypedOperation) -> Option<Self> {
        let TypedWork::Draws { pass, draws } = &operation.work else {
            return None;
        };
        Some(Self {
            device: device.clone(),
            operation: operation.id,
            textures: operation.textures.clone(),
            buffers: operation.buffers.clone(),
            pass: pass.clone(),
            draws: draws.clone(),
        })
    }

    /// Whether `operation` is what this was copied from, on the same device.
    pub(super) fn admits(&self, device: &wgpu::Device, operation: &TypedOperation) -> bool {
        // Every field is named so that one added to the operation has to be sorted into the
        // comparison or deliberately left out of it.
        let TypedOperation {
            id,
            textures,
            buffers,
            work,
            // The recording holds this memo; it is not part of what the checks read.
            recording: _,
        } = operation;
        let TypedWork::Draws { pass, draws } = work else {
            return false;
        };
        self.device == *device
            && self.operation == *id
            && all_same(&self.textures, textures, same_use)
            && all_same(&self.buffers, buffers, same_buffer_use)
            && same_pass(&self.pass, pass)
            && all_same(&self.draws, draws, CheckedDraw::same_packet)
    }
}

fn all_same<T>(a: &[T], b: &[T], same: impl Fn(&T, &T) -> bool) -> bool {
    a.len() == b.len() && a.iter().zip(b).all(|(a, b)| same(a, b))
}

// Each comparison below destructures its structs, so that a field added to one of them fails to
// compile here until it is either compared or deliberately ignored.

fn same_option<T>(a: Option<&T>, b: Option<&T>, same: impl Fn(&T, &T) -> bool) -> bool {
    match (a, b) {
        (None, None) => true,
        (Some(a), Some(b)) => same(a, b),
        _ => false,
    }
}

/// The same allocation, backing, range and version, with the same lease owner.
fn same_view(a: &CheckedView, b: &CheckedView) -> bool {
    let CheckedView {
        allocation,
        range,
        version,
        view,
        dimension,
        format,
        usage,
        lease,
        ..
    } = a;
    *allocation == b.allocation
        && *view == b.view
        && *range == b.range
        && *version == b.version
        && *format == b.format
        && *usage == b.usage
        && *dimension == b.dimension
        && same_option(
            lease.as_ref(),
            b.lease.as_ref(),
            worldrunner_render_gpu::submission::FrameLease::same_owner,
        )
}

fn same_use(a: &ResourceUse, b: &ResourceUse) -> bool {
    let ResourceUse {
        view,
        before,
        access,
        kind,
        store,
    } = a;
    same_view(view, &b.view)
        && *before == b.before
        && *access == b.access
        && *kind == b.kind
        && *store == b.store
}

fn same_buffer_use(a: &BufferUse, b: &BufferUse) -> bool {
    let BufferUse {
        view,
        before,
        access,
        kind,
    } = a;
    *view == b.view && *before == b.before && *access == b.access && *kind == b.kind
}

fn same_color(a: &ColorAttachment, b: &ColorAttachment) -> bool {
    let ColorAttachment {
        view,
        before,
        load,
        store,
        resolve,
    } = a;
    same_view(view, &b.view)
        && *before == b.before
        && *load == b.load
        && *store == b.store
        && same_option(resolve.as_ref(), b.resolve.as_ref(), same_view)
}

fn same_depth(a: &DepthAttachment, b: &DepthAttachment) -> bool {
    let DepthAttachment {
        view,
        before,
        load,
        store,
        read_only,
    } = a;
    same_view(view, &b.view)
        && *before == b.before
        && *load == b.load
        && *store == b.store
        && *read_only == b.read_only
}

fn same_pass(a: &RasterPass, b: &RasterPass) -> bool {
    let RasterPass {
        id,
        colors,
        depth,
        uses,
        bindings,
    } = a;
    *id == b.id
        && all_same(colors, &b.colors, |a, b| {
            same_option(a.as_ref(), b.as_ref(), same_color)
        })
        && same_option(depth.as_ref(), b.depth.as_ref(), same_depth)
        && all_same(uses, &b.uses, same_use)
        && all_same(bindings, &b.bindings, |a: &CheckedBindings, b| {
            Arc::ptr_eq(&a.0, &b.0)
        })
}
