use super::pass_plan::{OpaqueRouting, PassPlanMut};
use crate::water::planning::{SnapshotFrame, snapshot_request, stock_snapshot_request};
use worldrunner_render_post::{FeatureDeclaration, FrameError, ResourceRef};

/// The snapshot banks a plan allocates from, and what else decides the reads it plans for.
pub(super) struct SnapshotState<'a, 'passes> {
    pub banks: &'a mut Option<[crate::water::snapshots::Snapshots; 3]>,
    pub overlay_depth: bool,
    pub before_alpha: bool,
    pub stock_reflections: bool,
    pub opaque: &'a OpaqueRouting<'passes>,
}

#[derive(Clone, Copy)]
pub(super) struct FrameFeatures<'a> {
    pub own: &'a [&'a FeatureDeclaration],
    pub retained: &'a [FeatureDeclaration],
    pub expected: Option<&'a super::snapshot_capture::ExpectedWrites>,
}

pub(super) fn plan(
    device: &wgpu::Device,
    state: SnapshotState<'_, '_>,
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
        stock_reflections,
        opaque,
    } = state;
    if overlay_depth {
        reads.push(ResourceRef::new("post-water depth"));
    }
    let request = snapshot_request(&reads).union(stock_snapshot_request(
        stock_reflections,
        water,
        before_alpha,
    ));
    if let Some(expected) = features.expected {
        expected.check(frame.slot, request, features.retained)?;
    }
    crate::water::planning::snapshot_feature(device, banks, frame, plan, opaque, request)
}
