//! The memo [`GameTargets::plan_pass`](super::GameTargets::plan_pass) keeps: it replans a pass
//! exactly when an input to its plan changed, and a frame that changes nothing replans nothing.
//! The tests run on wgpu's no-op device, where a texture carries no contents.
use super::{
    ColorOutput, DepthAccess, GamePassSpec, GameTargets, SnapshotReads, TargetDeclaration,
    TargetExtent, TargetStore,
};
use std::sync::Arc;
use worldrunner_render_post::{
    AttachmentDeclaration, AttachmentLoad, FeaturePass, FrameError, GamePlace, PassDeclaration,
    PassSlot, PlanningViews, ResourceRef,
};

const COLOR: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8UnormSrgb;
const SIZE: [u32; 2] = [8, 8];

fn store(kept: bool) -> Arc<TargetStore> {
    let (device, _queue) = wgpu::Device::noop(&wgpu::DeviceDescriptor::default());
    let declaration = TargetDeclaration::new("memo kept", COLOR, TargetExtent::Fixed(SIZE));
    let kept = if kept {
        declaration.persistent()
    } else {
        declaration
    };
    Arc::new(TargetStore::build(
        &device,
        None,
        &[
            kept,
            TargetDeclaration::new("memo fresh", COLOR, TargetExtent::Frame),
        ],
        SIZE,
    ))
}

fn targets(kept: bool) -> GameTargets {
    GameTargets::new(store(kept))
}

/// The frame's Opaque pass, the source a pass before the opaque ones takes its attachments from:
/// the frame's colour and the combined depth, the two the planning walk copies into the pass it
/// places.
fn opaque() -> PassDeclaration {
    let mut pass = PassDeclaration::new(PassSlot::Opaque);
    pass.color = Some(AttachmentDeclaration {
        resource: ResourceRef::new("scene color"),
        format: COLOR,
        size: SIZE,
        samples: 1,
        load: AttachmentLoad::ClearColor(wgpu::Color::BLACK),
        store: wgpu::StoreOp::Store,
        read_only: false,
    });
    pass.depth = Some(AttachmentDeclaration {
        resource: ResourceRef::new("scene depth"),
        format: wgpu::TextureFormat::Depth32FloatStencil8,
        size: SIZE,
        samples: 1,
        load: AttachmentLoad::ClearDepth(1.0),
        store: wgpu::StoreOp::Store,
        read_only: false,
    });
    pass
}

/// Plans `spec` against `passes` and returns the plan and the views it added.
fn plan(
    targets: &GameTargets,
    spec: &GamePassSpec,
    passes: &[PassDeclaration],
) -> Result<(FeaturePass, PassDeclaration, usize), FrameError> {
    let mut passes = passes.to_vec();
    let mut ordered = Vec::new();
    let mut views = PlanningViews::new(&mut ordered);
    let feature = targets.plan_pass(spec, &mut passes, &mut views)?;
    let declared = passes.last().cloned().expect("a planned pass was declared");
    Ok((feature, declared, ordered.len()))
}

fn spec() -> GamePassSpec {
    GamePassSpec::new(GamePlace::BeforeOpaque, 0)
        .writing([ColorOutput::Frame])
        .with_depth(DepthAccess::ReadWrite)
}

#[test]
fn a_second_frame_that_changes_nothing_replans_nothing() {
    let targets = targets(false);
    let passes = [opaque()];
    let first = plan(&targets, &spec(), &passes).unwrap();
    let computed = targets.plan_computations();
    let second = plan(&targets, &spec(), &passes).unwrap();
    assert_eq!(first, second, "the memoized plan equals the fresh one");
    assert_eq!(
        targets.plan_computations(),
        computed,
        "an unchanged frame replanned the pass"
    );
}

#[test]
fn a_changed_spec_replans_the_pass() {
    let targets = targets(false);
    let passes = [opaque()];
    plan(&targets, &spec(), &passes).unwrap();
    let computed = targets.plan_computations();
    let other = GamePassSpec::new(GamePlace::BeforeOpaque, 1)
        .writing([ColorOutput::Frame])
        .with_depth(DepthAccess::ReadWrite);
    plan(&targets, &other, &passes).unwrap();
    assert_eq!(targets.plan_computations(), computed + 1);
}

#[test]
fn a_changed_source_attachment_replans_the_pass() {
    let targets = targets(false);
    let passes = [opaque()];
    plan(&targets, &spec(), &passes).unwrap();
    let computed = targets.plan_computations();
    let mut richer = opaque();
    richer.color = Some(AttachmentDeclaration {
        resource: ResourceRef::new("scene color"),
        format: wgpu::TextureFormat::Rgba16Float,
        size: SIZE,
        samples: 1,
        load: AttachmentLoad::ClearColor(wgpu::Color::BLACK),
        store: wgpu::StoreOp::Store,
        read_only: false,
    });
    plan(&targets, &spec(), &[richer]).unwrap();
    assert_eq!(targets.plan_computations(), computed + 1);
}

#[test]
fn a_changed_pass_list_replans_the_pass() {
    let targets = targets(false);
    let passes = [opaque()];
    plan(&targets, &spec(), &passes).unwrap();
    let computed = targets.plan_computations();
    // The key holds the list's entries, so a list that holds one more pass plans again.
    let mut longer = vec![opaque()];
    longer.push(PassDeclaration::new(PassSlot::ContourIds));
    plan(&targets, &spec(), &longer).unwrap();
    assert_eq!(targets.plan_computations(), computed + 1);
}

#[test]
fn a_changed_written_state_replans_the_pass() {
    let targets = targets(true);
    let passes = [opaque()];
    plan(&targets, &spec(), &passes).unwrap();
    let computed = targets.plan_computations();
    // A submitted frame records what it wrote in the kept target.
    let backing = targets.store().backing("memo kept").unwrap();
    backing.record(&[super::targets::SubresourceWrite {
        layer: 0,
        mip: 0,
        stored: true,
    }]);
    let (feature, declared, views) = plan(&targets, &spec(), &passes).unwrap();
    assert_eq!(targets.plan_computations(), computed + 1);
    // The plan now says the frame's colour is kept: the source's clear is unchanged, but the
    // target's retained state decides the load of a pass that writes it.
    assert!(targets.is_written("memo kept", 0));
    assert_eq!(
        declared.color.as_ref().unwrap().resource,
        ResourceRef::new("scene color")
    );
    // The frame's colour is a stock resource the frame's own planning supplies, so the plan
    // adds no view of it.
    assert_eq!(views, 0);
    assert!(feature.reads.is_empty());
}

#[test]
fn a_plan_adds_exactly_one_pass_and_no_duplicate_entry() {
    let targets = targets(false);
    let spec = spec();
    let listed = [opaque()];
    let mut passes = listed.to_vec();
    let mut ordered = Vec::new();
    targets
        .plan_pass(&spec, &mut passes, &mut PlanningViews::new(&mut ordered))
        .unwrap();
    assert_eq!(passes.len(), listed.len() + 1, "one pass per plan");
    // A second plan of the same spec on a second list replays the memoized entry.
    let mut replayed = listed.to_vec();
    targets
        .plan_pass(
            &spec,
            &mut replayed,
            &mut PlanningViews::new(&mut Vec::new()),
        )
        .unwrap();
    assert_eq!(replayed.len(), listed.len() + 1, "the replay adds one pass");
    assert_eq!(passes[1].entry(), replayed[1].entry());
    let entries: Vec<_> = replayed.iter().map(PassDeclaration::entry).collect();
    let mut unique = entries.clone();
    unique.sort();
    unique.dedup();
    assert_eq!(unique.len(), entries.len(), "no duplicate entry");
}

#[test]
fn a_refusal_is_not_recorded_and_leaves_nothing_behind() {
    let targets = targets(false);
    let passes = [opaque()];
    let undeclared = GamePassSpec::new(GamePlace::BeforeOpaque, 0)
        .writing([ColorOutput::Target(ResourceRef::new("no such target"))]);
    let mut passes = passes.to_vec();
    let mut ordered = Vec::new();
    let error = targets.plan_pass(
        &undeclared,
        &mut passes,
        &mut PlanningViews::new(&mut ordered),
    );
    assert!(matches!(error, Err(FrameError::AttachmentView(_))));
    assert_eq!(passes.len(), 1, "a refusal adds no pass");
    assert!(ordered.is_empty(), "a refusal adds no view");
    assert_eq!(
        targets.plan_computations(),
        0,
        "a refusal computes no memoized plan"
    );
}

#[test]
fn the_memo_is_keyed_on_the_snapshots_a_feature_declares() {
    let store = store(false);
    let reading = GameTargets::new(store.clone()).with_snapshot_reads(SnapshotReads::ALL);
    let partial = GameTargets::new(store).with_snapshot_reads(SnapshotReads {
        color: true,
        ..SnapshotReads::NONE
    });
    let passes = [opaque()];
    let spec = GamePassSpec::new(GamePlace::AfterOpaqueSnapshots, 0)
        .writing([ColorOutput::Frame])
        .reading_snapshots(SnapshotReads {
            device_depth: true,
            ..SnapshotReads::NONE
        });
    plan(&reading, &spec, &passes).unwrap();
    let computed = reading.plan_computations();
    plan(&reading, &spec, &passes).unwrap();
    assert_eq!(
        reading.plan_computations(),
        computed,
        "an unchanged frame replans nothing"
    );
    // The same store plans through a feature that declared fewer snapshots: the key differs
    // because the feature's declaration is an input to the plan, and the narrower feature
    // refuses the read its own check owns.
    assert!(matches!(
        plan(&partial, &spec, &passes),
        Err(FrameError::FeaturePreparation { .. })
    ));
}

#[test]
fn clones_of_one_generation_share_the_memo() {
    let targets = targets(false);
    let passes = [opaque()];
    plan(&targets, &spec(), &passes).unwrap();
    let computed = targets.plan_computations();
    let clone = targets.clone();
    plan(&clone, &spec(), &passes).unwrap();
    assert_eq!(
        clone.plan_computations(),
        computed,
        "a clone plans through the same memo"
    );
    assert_eq!(targets.plan_computations(), computed);
}

#[test]
fn the_memo_keeps_a_plan_beyond_one_frame_and_returns_to_it() {
    let targets = targets(false);
    let passes = [opaque()];
    let first = plan(&targets, &spec(), &passes).unwrap();
    let other = GamePassSpec::new(GamePlace::BeforeOpaque, 1)
        .writing([ColorOutput::Frame])
        .with_depth(DepthAccess::ReadOnlySampled);
    let second = plan(&targets, &other, &passes).unwrap();
    let computed = targets.plan_computations();
    // A later frame returns to the first spec: its plan is still there.
    let again = plan(&targets, &spec(), &passes).unwrap();
    assert_eq!(first, again);
    assert_eq!(second.0, plan(&targets, &other, &passes).unwrap().0);
    assert_eq!(targets.plan_computations(), computed, "neither replanned");
}
