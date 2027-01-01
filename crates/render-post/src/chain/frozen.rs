//! The frozen-plan entry of the post chain.
use super::PostChain;
use crate::StageFactory;

impl<F: StageFactory> PostChain<F> {
    /// The declarations validation reads: borrowed resident features precede retained
    /// registrations.
    pub(super) fn declarations(
        &self,
        borrowed: &[crate::BorrowedFeature<'_>],
    ) -> Vec<crate::FeatureDeclaration> {
        borrowed
            .iter()
            .map(|feature| feature.declaration.clone())
            .chain(
                self.features
                    .iter()
                    .map(|feature| feature.declaration.clone()),
            )
            .collect()
    }

    /// Encodes a frozen plan exactly as given: nothing adds, removes or sorts its entries.
    ///
    /// The plan is admitted before any feature prepares. It meets the contract checks of
    /// [`Self::encode_geometry`], and also the orders the stock passes need, which a plan built
    /// by the stock builder satisfies by construction and a caller's plan can break: contours,
    /// reflection tracing and scene-color reflection resolves follow every Opaque entry, and a
    /// depth read follows the entry that completes the depth. Native operations must also
    /// respect depth completion and leave the scene colour written by the game's
    /// [`FrameState::Final`](crate::FrameState::Final) passes intact.
    ///
    /// # Errors
    /// [`crate::FrameError::StockOrder`] or [`crate::FrameError::IncompleteDepth`] for those
    /// orders, and the errors of [`Self::encode_geometry`]. Native accesses are checked as
    /// the plan compiles, before any feature prepares.
    pub fn encode_frozen(
        &mut self,
        device: &wgpu::Device,
        encoder: &mut wgpu::CommandEncoder,
        plan: &crate::FramePlan<'_>,
        borrowed: &mut [crate::BorrowedFeature<'_>],
    ) -> Result<(), crate::FrameError> {
        let declarations = self.declarations(borrowed);
        self.encode_entries(super::entries::EntryEncoding {
            device,
            encoder,
            plan,
            borrowed,
            declarations: &declarations,
            checks: super::admitted::Checks::StockOrder,
        })
    }
}
