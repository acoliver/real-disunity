//! The scene colour finished by a `FrameState::Final` pass may still be read back.
use super::{AllocationKey, FrameError, PassDeclaration, PassEntry, ResourceRef, TextureRange};
use crate::{FrameState, PassSlot};

struct FinishedColor {
    key: AllocationKey,
    range: TextureRange,
    index: usize,
    pass: PassEntry,
}

pub(super) struct NativeBeforePost(Vec<FinishedColor>);

impl NativeBeforePost {
    pub(super) fn resolve(
        passes: &[PassDeclaration],
        allocation: impl Fn(ResourceRef) -> Result<AllocationKey, FrameError>,
    ) -> Result<Self, FrameError> {
        let mut finished = Vec::new();
        let stock = passes
            .iter()
            .find(|pass| pass.entry() == PassEntry::new(PassSlot::Opaque));
        let targets = crate::frame::scene_colors(passes, stock);
        for (index, pass) in passes.iter().enumerate() {
            if pass.game.as_ref().and_then(|game| game.state) != Some(FrameState::Final) {
                continue;
            }
            for (resource, _) in pass.written() {
                let key = allocation(resource)?;
                let mut scene = false;
                for target in targets.clone() {
                    scene |= target.mip == resource.mip
                        && target.layer == resource.layer
                        && allocation(target)? == key;
                }
                if !scene {
                    continue;
                }
                let range =
                    TextureRange::single(resource.mip, resource.layer, wgpu::TextureAspect::All);
                // The last such pass finishes the colour, so it replaces an earlier one.
                finished.retain(|color: &FinishedColor| {
                    color.key != key || !color.range.overlaps(&range)
                });
                finished.push(FinishedColor {
                    key,
                    range,
                    index,
                    pass: pass.entry(),
                });
            }
        }
        Ok(Self(finished))
    }

    pub(super) fn check(
        &self,
        preceding: usize,
        program: PassEntry,
        key: AllocationKey,
        range: &TextureRange,
    ) -> Result<(), FrameError> {
        if let Some(color) = self.0.iter().find(|color| {
            color.index < preceding && color.key == key && color.range.overlaps(range)
        }) {
            return Err(FrameError::StockOrder {
                pass: color.pass,
                needs: program,
            });
        }
        Ok(())
    }
}

#[cfg(test)]
#[path = "before_post_tests.rs"]
mod tests;
