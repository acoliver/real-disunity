use super::validation::{Cell, TextureAccess, aspect_cells};
use super::{AccessMode, AllocationKey, ContractError, UseKind};
use crate::plan_hash::{PlanMap, PlanSet};

/// Tracks prior uses of a cell only for allocations that can conflict in this operation.
pub(super) struct TextureHazards {
    candidates: PlanSet<AllocationKey>,
    seen: PlanMap<Cell, PriorUses>,
    restrict_depth_sampling: bool,
}

impl TextureHazards {
    pub(super) fn new<'a>(
        device: &wgpu::Device,
        uses: impl Iterator<Item = TextureAccess<'a>> + Clone,
    ) -> Self {
        let multiple = uses.clone().nth(1).is_some();
        let restrict_depth_sampling = multiple
            && uses.clone().any(is_attachment_read)
            && device.adapter_info().backend == wgpu::Backend::Gl;
        let candidates = if multiple {
            uses.filter(|usage| {
                usage.access != AccessMode::Read
                    || (restrict_depth_sampling && is_attachment_read(*usage))
            })
            .map(|usage| usage.view.allocation)
            .collect()
        } else {
            PlanSet::default()
        };
        Self {
            candidates,
            seen: PlanMap::default(),
            restrict_depth_sampling,
        }
    }

    pub(super) fn check(&mut self, usage: TextureAccess<'_>) -> Result<(), ContractError> {
        let view = usage.view;
        let key = view.allocation;
        if !self.candidates.contains(&key) {
            return Ok(());
        }
        let aspects = aspect_cells(view.view().texture().format(), view.range.aspect);
        for mip in view.range.mips.clone() {
            for layer in view.range.layers.clone() {
                for &aspect in aspects {
                    #[cfg(debug_assertions)]
                    super::texture_validation_test_support::probe();
                    self.seen
                        .entry((key, mip, layer, aspect))
                        .or_default()
                        .check(usage, self.restrict_depth_sampling)?;
                }
            }
        }
        Ok(())
    }
}

fn is_attachment_read(usage: TextureAccess<'_>) -> bool {
    usage.access == AccessMode::Read && usage.kind == UseKind::Attachment
}

#[derive(Default)]
struct PriorUses {
    write: bool,
    attachment: bool,
    other: bool,
}

impl PriorUses {
    fn check(
        &mut self,
        usage: TextureAccess<'_>,
        restrict_depth_sampling: bool,
    ) -> Result<(), ContractError> {
        let write = usage.access != AccessMode::Read;
        let attachment = usage.kind == UseKind::Attachment;
        let key = usage.view.allocation;
        if self.write || (write && (self.attachment || self.other)) {
            return Err(ContractError::Hazard(key));
        }
        // GLES lacks read-only depth/stencil attachment transitions.
        if restrict_depth_sampling
            && ((attachment && self.other) || (!attachment && self.attachment))
        {
            return Err(ContractError::DepthSampling(key));
        }
        self.write |= write;
        self.attachment |= attachment;
        self.other |= !attachment;
        Ok(())
    }
}
