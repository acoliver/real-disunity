//! The scene colour finished by a `BeforePost` pass may still be read back.
use super::{AllocationKey, FrameError, PassDeclaration, PassEntry, ResourceRef, TextureRange};
use crate::{GamePlace, PassSlot};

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
            if pass.slot != PassSlot::Game(GamePlace::BeforePost) {
                continue;
            }
            for (resource, _) in pass.written() {
                let key = allocation(resource)?;
                for target in targets.clone() {
                    if target.mip == resource.mip
                        && target.layer == resource.layer
                        && allocation(target)? == key
                    {
                        finished.push(FinishedColor {
                            key,
                            range: TextureRange::single(
                                resource.mip,
                                resource.layer,
                                wgpu::TextureAspect::All,
                            ),
                            index,
                            pass: pass.entry(),
                        });
                        break;
                    }
                }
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
