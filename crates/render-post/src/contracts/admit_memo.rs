//! What a draw operation was last admitted against, kept on the recording its clones share.
//!
//! A replayed draw list admits the same stored operation every update. Its operation-local
//! checks (attachments, in-pass texture hazards, buffer overlap, packet coverage, buffer scopes)
//! read only the operation and the resources it names, so they hold again when the operation is
//! unchanged, the device is the same and every view names the same allocation, backing, range,
//! version and frame lease owner. The live version walks and uncovered binding-lease checks run
//! on every admission. Packet backing freshness is reusable only for this snapshot and revision.
use super::{
    BufferUse, CheckedBindings, CheckedDraw, CheckedView, ColorAttachment, DepthAttachment,
    RasterPass, ResourceRegistry, ResourceUse, TypedOperation, TypedWork,
};
use rustc_hash::{FxBuildHasher, FxHashSet};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

/// A copy of the parts of a draw operation that its operation-local checks read.
pub(super) struct Admitted {
    device: wgpu::Device,
    operation: super::RasterId,
    textures: Arc<Vec<ResourceUse>>,
    buffers: Arc<Vec<BufferUse>>,
    pass: RasterPass,
    draws: Arc<Vec<CheckedDraw>>,
    distinct_draws: Vec<usize>,
    checked_revision: AtomicU64,
    uncovered_leases: Vec<super::CheckedView>,
}

impl Admitted {
    /// `None` unless `operation` is draw work.
    pub(super) fn of(device: &wgpu::Device, operation: &TypedOperation) -> Option<Self> {
        let TypedWork::Draws { pass, draws } = &operation.work else {
            return None;
        };
        let mut seen = FxHashSet::with_capacity_and_hasher(draws.len(), FxBuildHasher);
        let distinct_draws: Vec<_> = draws
            .iter()
            .enumerate()
            .filter_map(|(index, draw)| seen.insert(draw.freshness_identity()).then_some(index))
            .collect();
        let uncovered_leases =
            uncovered_leased_views(distinct_draws.iter().map(|&i| &draws[i]), &pass.uses);
        Some(Self {
            device: device.clone(),
            operation: operation.id,
            textures: Arc::clone(&operation.textures),
            buffers: Arc::clone(&operation.buffers),
            pass: pass.clone(),
            draws: Arc::clone(draws),
            distinct_draws,
            checked_revision: AtomicU64::new(u64::MAX),
            uncovered_leases,
        })
    }

    /// Checks leases missing from the declarations before packet checks can be skipped.
    pub(super) fn check_uncovered_leases(
        &self,
        registry: &ResourceRegistry,
    ) -> Result<(), super::ContractError> {
        for view in &self.uncovered_leases {
            registry.check_view(view)?;
        }
        Ok(())
    }

    /// Checks each distinct packet once when this exact admitted snapshot has not succeeded
    /// against the registry's current backing revision.
    pub(super) fn check_draws_fresh(
        &self,
        registry: &ResourceRegistry,
    ) -> Result<(), super::ContractError> {
        // The initial sentinel never authorizes reuse, even at that revision.
        let revision = registry.backing_revision;
        if revision != u64::MAX && self.checked_revision.load(Ordering::Relaxed) == revision {
            super::encode_stats::add(
                super::encode_stats::Count::DrawsPacketReused,
                self.distinct_draws.len(),
            );
            return Ok(());
        }
        for &index in &self.distinct_draws {
            super::encode_stats::add(super::encode_stats::Count::DrawsFreshChecked, 1);
            self.draws[index].check_fresh(registry)?;
        }
        self.checked_revision.store(revision, Ordering::Relaxed);
        Ok(())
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
            && (Arc::ptr_eq(&self.textures, textures)
                || all_same(&self.textures, textures, same_use))
            && (Arc::ptr_eq(&self.buffers, buffers)
                || all_same(&self.buffers, buffers, same_buffer_use))
            && same_pass(&self.pass, pass)
            && (Arc::ptr_eq(&self.draws, draws)
                || all_same(&self.draws, draws, CheckedDraw::same_packet))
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
        && (Arc::ptr_eq(uses, &b.uses) || all_same(uses, &b.uses, same_use))
        && all_same(bindings, &b.bindings, |a: &CheckedBindings, b| {
            Arc::ptr_eq(&a.0, &b.0)
        })
}

/// Keeps one live check per leased allocation whose owner is absent from the declarations.
fn uncovered_leased_views<'a>(
    draws: impl Iterator<Item = &'a CheckedDraw>,
    uses: &[ResourceUse],
) -> Vec<CheckedView> {
    let mut uncovered = Vec::new();
    for draw in draws {
        for binding in draw.bindings() {
            for entry in &binding.0.entries {
                let view = &entry.view;
                let Some(lease) = view.lease.as_ref() else {
                    continue;
                };
                let covered = uses.iter().any(|usage| {
                    usage.view.allocation == view.allocation
                        && usage
                            .view
                            .lease
                            .as_ref()
                            .is_some_and(|declared| declared.same_owner(lease))
                });
                let already_checked = uncovered.iter().any(|checked: &super::CheckedView| {
                    checked.allocation == view.allocation
                        && checked
                            .lease
                            .as_ref()
                            .is_some_and(|checked| checked.same_owner(lease))
                });
                if !covered && !already_checked {
                    uncovered.push(view.clone());
                }
            }
        }
    }
    uncovered
}
