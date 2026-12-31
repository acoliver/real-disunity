//! Declaring a game's compute passes in the frame's pass list.
//!
//! A compute pass has a [`GamePassId`] and an optional [`FrameState`]. Render and compute passes
//! use distinct IDs. The frame orders and validates it with every other pass. It attaches nothing.
//! It writes single (layer, mip) subresources of declared targets through storage images and reads
//! what earlier passes wrote, so a later pass may read what it writes. The feature that plans it
//! stages its prepared dispatches with
//! [`PrepareContext::record_in_compute_pass`](worldrunner_render_post::PrepareContext::record_in_compute_pass),
//! and the frame records them in one compute pass at the pass's ordered position.
use super::snapshots::SnapshotReads;
use super::targets::GameTargets;
use worldrunner_render_post::{
    FeaturePass, FrameError, FrameState, GameFeatureId, GamePassId, PassDeclaration, PassEntry,
    PassSlot, PlanningViews, ResourceRef, StorageWrite,
};

/// A game compute pass: where it sits, what it reads and which levels of declared targets it
/// writes.
#[derive(Clone, Debug, PartialEq)]
pub struct GameComputeSpec {
    /// Stable identity of this pass.
    pub id: GamePassId,
    /// Frame window for this ordinary pass. Required when it writes frame colour or depth.
    pub state: Option<FrameState>,
    /// Features whose passes this pass follows.
    pub over: Vec<GameFeatureId>,
    /// Whether this prefix pass follows the stock G-buffer pass.
    pub over_stock_gbuffer: bool,
    /// Layers of declared targets the pass samples, each a read of every mip of the layer, as for
    /// [`GamePassSpec::reads`](super::GamePassSpec::reads).
    pub reads: Vec<ResourceRef>,
    /// Single (layer, mip) subresources of declared targets the pass samples.
    pub mip_reads: Vec<ResourceRef>,
    /// Stock products of the frame the pass samples, such as the post-water depth;
    /// frame validation refuses the frame when no earlier pass produces them.
    pub frame_reads: Vec<ResourceRef>,
    /// The frame's opaque snapshots the pass samples, which its factory must have declared.
    pub snapshots: SnapshotReads,
    /// Single (layer, mip) subresources of declared targets the pass writes, named with
    /// [`TargetDeclaration::mip`](super::TargetDeclaration::mip). Each target needs
    /// `STORAGE_BINDING`. The pass may not read what it writes: a dispatch of the pass reads what
    /// an earlier dispatch of it wrote without declaring it.
    pub writes: Vec<ResourceRef>,
}

impl GameComputeSpec {
    pub fn new(id: GamePassId) -> Self {
        Self {
            id,
            state: None,
            over: Vec::new(),
            over_stock_gbuffer: false,
            reads: Vec::new(),
            mip_reads: Vec::new(),
            frame_reads: Vec::new(),
            snapshots: SnapshotReads::NONE,
            writes: Vec::new(),
        }
    }

    pub fn entry(&self) -> PassEntry {
        PassEntry::new(PassSlot::Game(self.id))
    }

    /// Sets the frame window for this pass.
    #[must_use]
    pub fn at(mut self, state: FrameState) -> Self {
        self.state = Some(state);
        self
    }

    /// Orders this pass after the named feature's passes.
    #[must_use]
    pub fn over(mut self, feature: GameFeatureId) -> Self {
        self.over.push(feature);
        self
    }

    /// Orders this prefix pass after the stock G-buffer pass.
    /// Refused outside the depth prefix.
    #[must_use]
    pub fn over_stock_gbuffer(mut self) -> Self {
        self.over_stock_gbuffer = true;
        self
    }

    /// Writes exactly these (layer, mip) subresources.
    #[must_use]
    pub fn writing_mips(mut self, writes: impl IntoIterator<Item = ResourceRef>) -> Self {
        self.writes.extend(writes);
        self
    }

    /// Samples every mip of these layers.
    #[must_use]
    pub fn reading(mut self, reads: impl IntoIterator<Item = ResourceRef>) -> Self {
        self.reads.extend(reads);
        self
    }

    /// Samples exactly these (layer, mip) subresources.
    #[must_use]
    pub fn reading_mips(mut self, mips: impl IntoIterator<Item = ResourceRef>) -> Self {
        self.mip_reads.extend(mips);
        self
    }

    /// Samples these stock products of the frame; see [`Self::frame_reads`].
    #[must_use]
    pub fn sampling_frame(mut self, reads: impl IntoIterator<Item = ResourceRef>) -> Self {
        self.frame_reads.extend(reads);
        self
    }

    /// Samples the frame's opaque snapshots `reads`.
    #[must_use]
    pub fn reading_snapshots(mut self, reads: SnapshotReads) -> Self {
        self.snapshots = self.snapshots.union(reads);
        self
    }
}

impl GameTargets {
    /// Adds the compute pass `spec` describes to the frame's pass list and the views it names to
    /// the binding table, and returns the declaration of the feature that stages work in it.
    ///
    /// Call this from [`FrameFeature::plan`](worldrunner_render_post::FrameFeature::plan), as
    /// [`Self::plan_pass`] for a render pass, and return the declarations together. The frame
    /// orders the pass by its state, feature order, declared dependencies and resource reads and
    /// writes. A read needs an earlier writer
    /// ([`FrameError::MissingProducer`] otherwise), and a pass after it may read what it writes.
    ///
    /// # Errors
    /// [`FrameError::UnsupportedEffect`] when planned by a depth-prefix feature, whose prefix is
    /// encoded apart, or when `over_stock_gbuffer` is used outside the depth prefix;
    /// [`FrameError::AttachmentView`] for a write of an undeclared target, layer or mip, or of a
    /// target without `STORAGE_BINDING`, and for a read of an undeclared one;
    /// [`FrameError::AttachmentHazard`] for a subresource written twice or read and written, and
    /// for a target that shares its name with another view of the frame;
    /// [`FrameError::FeaturePreparation`] for snapshots the factory did not declare. Nothing is
    /// planned on any refusal.
    pub fn plan_compute_pass(
        &self,
        spec: &GameComputeSpec,
        passes: &mut Vec<PassDeclaration>,
        views: &mut PlanningViews<'_>,
    ) -> Result<FeaturePass, FrameError> {
        if self.depth_prefix() {
            return Err(FrameError::UnsupportedEffect(
                "a game compute pass runs only after the depth prefix, from the ordinary feature",
            ));
        }
        if spec.over_stock_gbuffer {
            return Err(FrameError::UnsupportedEffect(
                "over_stock_gbuffer requires a depth-prefix pass",
            ));
        }
        let mut added = Vec::new();
        let mut writes = Vec::new();
        for (index, &resource) in spec.writes.iter().enumerate() {
            let view = self.view(resource)?;
            if !view
                .texture()
                .usage()
                .contains(wgpu::TextureUsages::STORAGE_BINDING)
            {
                return Err(FrameError::AttachmentView(resource));
            }
            if spec.writes[..index].contains(&resource) {
                return Err(FrameError::AttachmentHazard(resource));
            }
            writes.push(StorageWrite::new(resource, view.format(), view.size()));
            added.push(view);
        }
        let target_reads = self.subresource_reads(&spec.reads, &spec.mip_reads);
        let mut reads = target_reads.clone();
        reads.extend(spec.frame_reads.iter().copied());
        reads.extend(spec.snapshots.resources());
        if let Some(read) = reads.iter().find(|read| spec.writes.contains(read)) {
            return Err(FrameError::AttachmentHazard(*read));
        }
        for read in target_reads {
            added.push(self.view(read)?);
        }
        self.check_snapshot_reads(spec.entry(), spec.snapshots)?;
        views.extend_checked(added)?;
        let mut declaration = PassDeclaration::compute_pass(PassSlot::Game(spec.id), 0, writes);
        declaration.game = Some(worldrunner_render_post::GameOrder {
            prefix: false,
            over_stock_gbuffer: false,
            state: spec.state,
            over: spec.over.clone(),
            reads: reads.clone(),
        });
        passes.push(declaration);
        Ok(FeaturePass {
            reads,
            ..FeaturePass::new(PassSlot::Game(spec.id))
        })
    }
}

#[cfg(test)]
#[path = "compute_tests.rs"]
mod tests;
