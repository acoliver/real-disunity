//! Counts the render passes that could have continued the pass recorded before them.

use super::encode_stats::{self, Count};
use super::{AccessMode, CheckedView, DepthAttachment, RasterPass, TypedOperation, TypedWork};
use crate::AttachmentLoad;

/// Follows the passes of one schedule in recording order.
#[derive(Default)]
pub(crate) struct PassJoins<'a> {
    earlier: Option<&'a TypedOperation>,
    /// Whether other work was recorded since the earlier pass.
    interrupted: bool,
}

impl<'a> PassJoins<'a> {
    /// Drops the earlier pass, after an entry whose own passes are not known here.
    pub(crate) fn forget(&mut self) {
        *self = Self::default();
    }

    pub(crate) fn record(&mut self, operation: &'a TypedOperation) {
        match &operation.work {
            TypedWork::Draws { .. } | TypedWork::Fullscreen { .. } => {
                if self
                    .earlier
                    .is_some_and(|earlier| continues(earlier, operation))
                {
                    let count = if self.interrupted {
                        Count::PassesSplitByWork
                    } else {
                        Count::PassesJoinable
                    };
                    encode_stats::add(count, 1);
                }
                self.earlier = Some(operation);
                self.interrupted = false;
            }
            TypedWork::Raster(_) | TypedWork::Resolve { .. } => self.forget(),
            _ => self.interrupted = true,
        }
    }
}

/// Whether the draws of `later` could have been recorded at the end of the pass of `earlier`.
/// Validation already refuses a pass that samples what it writes as an attachment.
fn continues(earlier: &TypedOperation, later: &TypedOperation) -> bool {
    let (Some(before), Some(after)) = (earlier.raster(), later.raster()) else {
        return false;
    };
    same_colors(before, after)
        && same_depth(before.depth.as_ref(), after.depth.as_ref())
        && writes_only_attachments(earlier, before)
        && writes_only_attachments(later, after)
        && !resolves_into_a_use(before, after)
}

fn same_colors(before: &RasterPass, after: &RasterPass) -> bool {
    before.colors.len() == after.colors.len()
        && before
            .colors
            .iter()
            .zip(&after.colors)
            .all(|pair| match pair {
                (Some(before), Some(after)) => {
                    same_place(&before.view, &after.view)
                        && before.store == wgpu::StoreOp::Store
                        && before.resolve.is_none()
                        && after.load == AttachmentLoad::Load
                }
                (None, None) => true,
                _ => false,
            })
}

fn same_depth(before: Option<&DepthAttachment>, after: Option<&DepthAttachment>) -> bool {
    match (before, after) {
        (Some(before), Some(after)) => {
            same_place(&before.view, &after.view)
                && before.read_only == after.read_only
                && before.store == wgpu::StoreOp::Store
                && after.load == AttachmentLoad::Load
        }
        (None, None) => true,
        _ => false,
    }
}

/// Versions are left out: every write makes a new one.
fn same_place(before: &CheckedView, after: &CheckedView) -> bool {
    before.allocation() == after.allocation()
        && before.range() == after.range()
        && before.format() == after.format()
        && before.dimension() == after.dimension()
}

/// A storage write needs a pass boundary before other draws may use what it wrote. Validation
/// requires every binding of a draw to be declared in these two lists.
fn writes_only_attachments(operation: &TypedOperation, pass: &RasterPass) -> bool {
    pass.uses
        .iter()
        .all(|usage| usage.access == AccessMode::Read)
        && operation
            .buffers
            .iter()
            .all(|usage| usage.access == AccessMode::Read)
}

/// One pass may not sample a texture and resolve into it.
fn resolves_into_a_use(before: &RasterPass, after: &RasterPass) -> bool {
    after
        .colors
        .iter()
        .flatten()
        .filter_map(|color| color.resolve.as_ref())
        .any(|target| {
            before
                .uses
                .iter()
                .any(|usage| usage.view.allocation() == target.allocation())
        })
}
