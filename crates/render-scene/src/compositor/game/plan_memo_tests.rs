//! The memo [`GameTargets::plan_pass`](super::GameTargets::plan_pass) keeps: it replans a pass
//! exactly when an input to its plan changed, and a frame that changes nothing replans nothing.
//! The tests run on wgpu's no-op device, where a texture carries no contents.
use super::{
    ColorOutput, DepthAccess, GamePassSpec, GameTargets, SnapshotReads, TargetDeclaration,
    TargetExtent, TargetStore,
};
use std::sync::Arc;
use worldrunner_render_post::{
    AttachmentDeclaration, AttachmentLoad, FeaturePass, FrameError, FrameState, GameFeatureId,
    GamePassId, PassDeclaration, PassSlot, PlanningViews, ResourceRef,
};

#[path = "plan_memo_prefix_tests.rs"]
mod prefix;

const COLOR: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8UnormSrgb;
const SIZE: [u32; 2] = [8, 8];
const FEATURE: GameFeatureId = GameFeatureId::new("memo tests");
const fn game_id(pass: &'static str, index: u32) -> GamePassId {
    GamePassId {
        feature: FEATURE,
        pass,
        index,
    }
}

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
    GamePassSpec::new(game_id("frame draw", 0))
        .at(FrameState::UnderOpaque)
        .writing([ColorOutput::Frame])
        .with_depth(DepthAccess::ReadWrite)
}

/// The depth-prefix place, which only the depth-prefix feature's `GameTargets` plans.
const AFTER_PREPASS: GamePassId = game_id("prefix draw", 0);
const NORMALS: ResourceRef = ResourceRef::new("prepass normals");
const MATERIAL: ResourceRef = ResourceRef::new("prepass material");

fn prefix_targets() -> GameTargets {
    GameTargets::for_depth_prefix(Arc::new(TargetStore::default()))
}

/// The stock depth/normal prepass: its colour is the product a pass at the place loads and
/// stores, and its depth is the one the pass completes.
fn prepass() -> PassDeclaration {
    let mut pass = PassDeclaration::new(PassSlot::DepthNormalPrepass);
    pass.color = Some(AttachmentDeclaration {
        resource: NORMALS,
        format: wgpu::TextureFormat::Rgba16Float,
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

fn prefix_spec() -> GamePassSpec {
    GamePassSpec::new(AFTER_PREPASS)
        .writing([ColorOutput::Prepass(NORMALS)])
        .with_depth(DepthAccess::ReadWrite)
}

/// Plans the depth-prefix pass through the memo and places what it places.
fn place_prefix(
    targets: &GameTargets,
    spec: &GamePassSpec,
    passes: &mut Vec<PassDeclaration>,
) -> Result<FeaturePass, FrameError> {
    let mut ordered = Vec::new();
    targets.plan_pass(spec, passes, &mut PlanningViews::new(&mut ordered))
}

#[test]
fn changing_sampled_layers_replaces_the_plan_for_one_occurrence() {
    let (device, _queue) = wgpu::Device::noop(&wgpu::DeviceDescriptor::default());
    let pages = TargetDeclaration::new("atlas", COLOR, TargetExtent::Fixed(SIZE))
        .layers(128)
        .mips(4)
        .persistent();
    let targets = GameTargets::new(Arc::new(TargetStore::build(&device, None, &[pages], SIZE)));
    let passes = [opaque()];
    let backing = targets.store().backing("atlas").unwrap();
    backing.record(&[super::targets::SubresourceWrite {
        layer: 1,
        mip: 2,
        stored: true,
    }]);
    let mut transitions = 0;
    for layer in (0..128).chain((0..127).rev()) {
        let page = ResourceRef {
            layer,
            ..ResourceRef::new("atlas")
        };
        let draw = spec().reading([page]);
        let fresh = layer_plan(&targets, &draw, &passes, false).unwrap();
        assert_eq!(layer_plan(&targets, &draw, &passes, true).unwrap(), fresh);
        assert_eq!(
            fresh.0.reads,
            (0..4)
                .map(|mip| ResourceRef { mip, ..page })
                .collect::<Vec<_>>()
        );
        assert_eq!(fresh.2.len(), 4);
        assert_eq!(layer_plan(&targets, &draw, &passes, true).unwrap(), fresh);
        transitions += 1;
    }
    assert_eq!(targets.plan_memo().retained_plans(), 1);
    assert_eq!(targets.plan_computations(), transitions);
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
fn an_unrelated_pass_does_not_invalidate_the_source() {
    let targets = targets(false);
    let first = plan(&targets, &spec(), &[opaque()]).unwrap();
    let computed = targets.plan_computations();
    let longer = [opaque(), PassDeclaration::new(PassSlot::ContourIds)];
    assert_eq!(plan(&targets, &spec(), &longer).unwrap(), first);
    assert_eq!(targets.plan_computations(), computed);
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
    let undeclared = GamePassSpec::new(game_id("frame draw", 0))
        .at(FrameState::UnderOpaque)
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
    let spec = GamePassSpec::new(game_id("snapshot draw", 0))
        .at(FrameState::OverSnapshots)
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
fn the_memo_keeps_a_plan_beyond_one_frame_and_returns_to_it() {
    let targets = targets(false);
    let passes = [opaque()];
    let first = plan(&targets, &spec(), &passes).unwrap();
    let other = GamePassSpec::new(game_id("frame draw", 1))
        .at(FrameState::UnderOpaque)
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

#[test]
fn prefix_and_full_frame_reuse_both_occurrences() {
    let targets = prefix_targets();
    let mut second = prefix_spec();
    second.id = game_id("prefix draw", 1);
    for _ in 0..2 {
        for mut passes in [vec![prepass()], vec![prepass(), opaque()]] {
            for spec in [prefix_spec(), second.clone()] {
                place_prefix(&targets, &spec, &mut passes).unwrap();
                assert_eq!(passes.last().unwrap().entry(), spec.entry());
            }
            assert_eq!(targets.plan_computations(), 2);
            assert_eq!(targets.plan_memo().retained_plans(), 2);
        }
    }
}

#[test]
fn a_removed_additional_product_misses_the_warm_plan_and_refuses_by_its_name() {
    let targets = prefix_targets();
    let spec = GamePassSpec::new(AFTER_PREPASS)
        .writing([
            ColorOutput::Prepass(NORMALS),
            ColorOutput::Prepass(MATERIAL),
        ])
        .with_depth(DepthAccess::ReadWrite);
    let mut full = prepass();
    full.additional_colors.push(AttachmentDeclaration {
        resource: MATERIAL,
        format: wgpu::TextureFormat::Rgba16Float,
        size: SIZE,
        samples: 1,
        load: AttachmentLoad::ClearColor(wgpu::Color::BLACK),
        store: wgpu::StoreOp::Store,
        read_only: false,
    });
    let passes = [full, opaque()];

    plan(&targets, &spec, &passes).unwrap();
    let computed = targets.plan_computations();
    for _ in 0..2 {
        assert!(matches!(plan(&targets, &spec, &[prepass(), opaque()]),
            Err(FrameError::AttachmentView(resource)) if resource == MATERIAL));
        assert_eq!(targets.plan_computations(), computed);
    }
    plan(&targets, &spec, &passes).unwrap();
    assert_eq!(targets.plan_computations(), computed);
}

#[test]
fn the_warm_cache_refuses_the_wrong_context_of_one_occurrence() {
    // One memo, one pass ID planned by each context: the depth-prefix feature warms its plan,
    // and the ordinary feature must not be served it. The wrong context is refused and computes
    // nothing, and the warm feature still hits afterwards.
    let (device, _queue) = wgpu::Device::noop(&wgpu::DeviceDescriptor::default());
    let store = Arc::new(TargetStore::build(
        &device,
        None,
        &[TargetDeclaration::new("memo kept", COLOR, TargetExtent::Fixed(SIZE)).persistent()],
        SIZE,
    ));
    let ordinary = GameTargets::new(store.clone());
    let prefix = GameTargets::for_depth_prefix(store);

    let mut listed = vec![prepass()];
    place_prefix(&prefix, &prefix_spec(), &mut listed).unwrap();
    let computed = prefix.plan_computations();
    assert!(matches!(
        plan(&ordinary, &prefix_spec(), &[prepass(), opaque()]),
        Err(FrameError::AttachmentView(NORMALS))
    ));
    assert_eq!(
        ordinary.plan_computations(),
        computed,
        "the wrong context computes nothing"
    );
    let mut again = vec![prepass()];
    place_prefix(&prefix, &prefix_spec(), &mut again).unwrap();
    assert_eq!(
        prefix.plan_computations(),
        computed,
        "the warm plan still hits"
    );

    // The other direction: the ordinary feature warms its plan, and the depth-prefix feature
    // plans the same spec and list against the same memo.
    let listed = [prepass(), opaque()];
    plan(&ordinary, &spec(), &listed).unwrap();
    let computed = ordinary.plan_computations();
    let retained = ordinary.plan_memo().retained_plans();
    assert!(matches!(
        plan(&prefix, &spec(), &listed),
        Err(FrameError::UnsupportedEffect(_))
    ));
    assert_eq!(
        prefix.plan_computations(),
        computed,
        "the wrong context computes nothing"
    );
    assert_eq!(
        ordinary.plan_memo().retained_plans(),
        retained,
        "the refusal leaves the memo as it was"
    );
}

#[test]
fn a_frame_without_the_place_source_misses_the_warm_prefix_plan() {
    let targets = prefix_targets();
    let spec = prefix_spec();
    let mut with_prepass = vec![prepass()];
    let first = place_prefix(&targets, &spec, &mut with_prepass).unwrap();
    let computed = targets.plan_computations();

    let mut without = vec![opaque()];
    assert!(matches!(
        place_prefix(&targets, &spec, &mut without),
        Err(FrameError::MissingPass(_))
    ));
    assert_eq!(without.len(), 1, "a refusal adds no pass");
    assert_eq!(targets.plan_computations(), computed);
    let mut back = vec![prepass()];
    assert_eq!(place_prefix(&targets, &spec, &mut back).unwrap(), first);
    assert_eq!(targets.plan_computations(), computed);
    assert_eq!(targets.plan_memo().retained_plans(), 1);
}

type Binding = (ResourceRef, bool, bool, wgpu::Texture);

fn layer_plan(
    targets: &GameTargets,
    spec: &GamePassSpec,
    passes: &[PassDeclaration],
    cached: bool,
) -> Result<(FeaturePass, Vec<PassDeclaration>, Vec<Binding>), FrameError> {
    let mut list = passes.to_vec();
    let mut ordered = Vec::new();
    let mut views = PlanningViews::new(&mut ordered);
    let feature = if cached {
        targets.plan_pass(spec, &mut list, &mut views)?
    } else {
        targets
            .plan_pass_uncached(
                spec,
                &*super::plan_memo::source_for_plan(targets, spec, passes)?,
            )?
            .place(&mut list, &mut views)?
    };
    Ok((feature, list, super::plan_memo_frame_tests::rows(&ordered)))
}

#[test]
fn a_changed_frame_store_reaches_the_placed_declaration() {
    let targets = targets(false);
    let mut source = opaque();
    for store in [
        wgpu::StoreOp::Store,
        wgpu::StoreOp::Discard,
        wgpu::StoreOp::Store,
    ] {
        source.color.as_mut().unwrap().store = store;
        let (_, output, _) = plan(&targets, &spec(), std::slice::from_ref(&source)).unwrap();
        assert_eq!(output.color.unwrap().store, store);
    }
}

#[test]
fn clear_colours_one_bit_apart_reach_the_placed_declaration() {
    let targets = targets(false);
    let mut source = opaque();
    let half = 0.5_f64.to_bits();
    for bits in [half, half + 1, half] {
        let color = wgpu::Color {
            r: f64::from_bits(bits),
            ..wgpu::Color::BLACK
        };
        source.color.as_mut().unwrap().load = AttachmentLoad::ClearColor(color);
        let (_, output, _) = plan(&targets, &spec(), std::slice::from_ref(&source)).unwrap();
        let AttachmentLoad::ClearColor(placed) = output.color.unwrap().load else {
            panic!("frame clear was lost");
        };
        assert_eq!(placed.r.to_bits(), bits);
    }
}

#[test]
fn historical_occurrences_do_not_displace_a_frequently_reused_plan() {
    let targets = targets(false);
    let passes = [opaque()];
    let stable = spec();
    let first = plan(&targets, &stable, &passes).unwrap();
    for occurrence in 1..=4096 {
        let mut transient = spec();
        transient.id = game_id("frame draw", occurrence);
        let placed = plan(&targets, &transient, &passes).unwrap();
        assert_eq!(placed.1.entry(), transient.entry());
        assert_eq!(plan(&targets, &stable, &passes).unwrap(), first);
    }
    assert_eq!(targets.plan_memo().retained_plans(), 1024);
    assert_eq!(targets.plan_computations(), 4097);
    // A retired ID is still valid. Replanning it cannot return the current occupant's plan.
    let mut retired = spec();
    retired.id = game_id("frame draw", 1);
    assert_eq!(
        plan(&targets, &retired, &passes).unwrap().1.entry(),
        retired.entry()
    );
    assert_eq!(targets.plan_computations(), 4098);
}

#[test]
fn revisiting_two_draws_reuses_both_plans_and_every_submitted_mip() {
    use super::targets::{FrameEffect, SubresourceWrite};
    use worldrunner_render_gpu::submission::SubmissionAuthority;

    let (device, queue) = wgpu::Device::noop(&wgpu::DeviceDescriptor::default());
    let authority = SubmissionAuthority::new(queue);
    let pages = TargetDeclaration::new("atlas", COLOR, TargetExtent::Fixed(SIZE))
        .layers(3)
        .mips(4)
        .persistent();
    let store = Arc::new(TargetStore::build(&device, None, &[pages], SIZE));
    let targets = GameTargets::for_depth_prefix(store.clone());
    let producer = GameTargets::new(store);
    let publish = |layer, submit| {
        let prepared = authority
            .prepare(&device, |_, frame| {
                FrameEffect {
                    backing: Arc::clone(producer.store().backing("atlas").unwrap()),
                    written: (0..4)
                        .map(|mip| SubresourceWrite {
                            layer,
                            mip,
                            stored: true,
                        })
                        .collect(),
                }
                .stage(frame);
                Ok::<_, FrameError>(())
            })
            .unwrap();
        if submit {
            prepared.submit().unwrap().index().unwrap();
        } else {
            drop(prepared);
        }
    };
    // Both banks read layer zero. Only the other layer changes at the edge.
    let draw = |bank| {
        let mut draw = prefix_spec();
        draw.id = game_id("prefix draw", bank);
        let layers = [0, bank + 1];
        let draw = draw.reading(layers.map(|layer| ResourceRef {
            layer,
            ..ResourceRef::new("atlas")
        }));
        let passes = [prepass()];
        let cached = layer_plan(&targets, &draw, &passes, true).unwrap();
        assert_eq!(cached, layer_plan(&targets, &draw, &passes, false).unwrap());
        assert_eq!(cached.2.len(), 8);
        for layer in layers {
            for mip in 0..4 {
                assert!(targets.is_mip_written("atlas", layer, mip));
                assert!(cached.2.iter().any(|(r, kept, _, _)| {
                    r.name == "atlas" && r.layer == layer && r.mip == mip && *kept
                }));
            }
        }
    };
    publish(0, true);
    publish(1, true);
    draw(0);
    publish(2, false);
    assert!(!targets.is_written("atlas", 2));
    draw(0);
    assert_eq!(targets.plan_computations(), 1);
    publish(2, true);
    // The changed written state may invalidate the initial draw. Warm both banks
    // before measuring revisits with unchanged declarations and published state.
    draw(1);
    draw(0);
    let warmed = targets.plan_computations();
    for bank in [1, 0].into_iter().cycle().take(64) {
        publish(bank + 1, true);
        draw(bank);
        assert_eq!(targets.plan_computations(), warmed);
        assert_eq!(targets.plan_memo().retained_plans(), 2);
    }
}

fn named_depth_store(size: [u32; 2]) -> Arc<TargetStore> {
    let (device, _queue) = wgpu::Device::noop(&wgpu::DeviceDescriptor::default());
    let depth = TargetDeclaration::new(
        "named depth",
        wgpu::TextureFormat::Depth32Float,
        TargetExtent::Fixed(size),
    );
    Arc::new(TargetStore::build(&device, None, &[depth], SIZE))
}

#[test]
fn named_depth_of_another_size_than_the_colour_is_refused() {
    let mismatch_targets = GameTargets::new(named_depth_store([4, 4]));
    let mismatch = GamePassSpec::new(game_id("frame draw", 0))
        .at(FrameState::UnderOpaque)
        .writing([ColorOutput::Frame])
        .with_depth_target(ResourceRef::new("named depth"), DepthAccess::ReadWrite);
    assert!(matches!(
        plan(&mismatch_targets, &mismatch, &[opaque()]),
        Err(FrameError::AttachmentContract(entry)) if entry == mismatch.entry()
    ));
}

#[test]
fn named_depth_beside_a_prepass_product_of_another_size_plans() {
    let prefix_targets = GameTargets::for_depth_prefix(named_depth_store(SIZE));
    let mut prepass = prepass();
    prepass.color.as_mut().unwrap().size = [4, 4];
    let prefix = GamePassSpec::new(game_id("prefix depth", 0))
        .writing([ColorOutput::Prepass(NORMALS)])
        .with_depth_target(ResourceRef::new("named depth"), DepthAccess::ReadWrite);
    let mut passes = vec![prepass];
    let mut ordered = Vec::new();
    assert!(
        prefix_targets
            .plan_pass(&prefix, &mut passes, &mut PlanningViews::new(&mut ordered))
            .is_ok()
    );
}
