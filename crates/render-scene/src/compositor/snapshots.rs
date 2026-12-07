use super::pass_plan::PassPlanMut;
use crate::water::planning::SnapshotFrame;
use worldrunner_render_post::{FeatureDeclaration, FrameError, ResourceRef};

/// The snapshot banks a plan allocates from, and what else decides the reads it plans for.
pub(super) struct SnapshotState<'a> {
    pub banks: &'a mut Option<[crate::water::snapshots::Snapshots; 3]>,
    /// Whether depth-tested overlay geometry reads the post-water depth.
    pub overlay_depth: bool,
    pub before_alpha: bool,
}

/// The declarations of the features of a frame, whose reads decide the snapshots.
#[derive(Clone, Copy)]
pub(super) struct FrameFeatures<'a> {
    /// The frame's own features, which the caller authored and the stock passes declared.
    pub own: &'a [&'a FeatureDeclaration],
    /// The features the frame retains.
    pub retained: &'a [FeatureDeclaration],
}

/// Plans the snapshots the declared reads ask for.
pub(super) fn plan(
    device: &wgpu::Device,
    state: SnapshotState<'_>,
    frame: SnapshotFrame<'_>,
    water: bool,
    plan: PassPlanMut<'_>,
    features: FrameFeatures<'_>,
) -> Result<crate::water::planning::SnapshotPlan, FrameError> {
    let mut reads: Vec<_> = features
        .own
        .iter()
        .copied()
        .chain(features.retained.iter())
        .flat_map(|feature| &feature.passes)
        .flat_map(|pass| &pass.reads)
        .copied()
        .collect();
    let SnapshotState {
        banks,
        overlay_depth,
        before_alpha,
    } = state;
    if overlay_depth {
        reads.push(ResourceRef::new("post-water depth"));
    }
    crate::water::planning::snapshot_feature(
        device,
        banks,
        frame,
        plan,
        &reads,
        water,
        before_alpha,
    )
}
