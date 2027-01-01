//! The place before post: where its passes sit among the stock passes, what they attach, and
//! the frames and combinations that refuse them.
use super::super::{ColorOutput, DepthAccess, GamePassSpec, GameTargets, TargetStore};
use super::{
    AttachmentLoad, COLOR, PassDeclaration, PassEntry, PassSlot, ResourceRef, attachment, opaque,
    prepass, raster, reconcile_loads, target,
};
use crate::compositor::forward_order::forward_order;
use std::sync::Arc;
use wgpu::CompareFunction;
use worldrunner_render_post::{
    FeatureDeclaration, FrameError, FrameState, GameFeatureId, GamePassId, PlanningViews,
    validate_frame,
};

const FEATURE: GameFeatureId = GameFeatureId::new("particles");
const REFLECTIONS: GameFeatureId = GameFeatureId::new("reflections");
const fn game_id(pass: &'static str, index: u32) -> GamePassId {
    GamePassId {
        feature: FEATURE,
        pass,
        index,
    }
}
const BEFORE_POST: GamePassId = game_id("frame particles", 0);
const SCENE_DEPTH: ResourceRef = ResourceRef::new("scene depth");

fn ordinary_targets() -> GameTargets {
    GameTargets::new(Arc::new(TargetStore::default()))
}

/// The stock screen-space pass after transparency, which loads the frame's colour and draws
/// the reflections over it.
fn screen_space() -> PassDeclaration {
    let mut pass = PassDeclaration::new(PassSlot::ScreenSpaceAfterTransparent);
    pass.color = Some(attachment(
        "scene color",
        COLOR,
        AttachmentLoad::Load,
        false,
    ));
    pass
}

fn particles() -> GamePassSpec {
    GamePassSpec::new(BEFORE_POST)
        .at(FrameState::Final)
        .writing([ColorOutput::Frame])
        .with_depth(DepthAccess::ReadOnlySampled)
}

#[test]
fn a_pass_before_post_draws_over_every_colour_writer_and_tests_and_samples_the_depth() {
    let targets = ordinary_targets();
    let mut passes = vec![opaque(AttachmentLoad::ClearDepth(1.0)), screen_space()];
    let mut ordered = Vec::new();
    let mut views = PlanningViews::new(&mut ordered);
    let reflections = GamePassSpec::new(GamePassId {
        feature: REFLECTIONS,
        pass: "frame composite",
        index: 0,
    })
    .at(FrameState::OverTransparency)
    .writing([ColorOutput::Frame]);
    let declared = [
        targets
            .plan_pass(&particles(), &mut passes, &mut views)
            .unwrap(),
        targets
            .plan_pass(&reflections, &mut passes, &mut views)
            .unwrap(),
    ];
    assert!(views.is_empty(), "the frame's own attachments need no view");
    assert_eq!(
        declared[0].reads,
        [SCENE_DEPTH],
        "the sampled depth is a read"
    );
    forward_order(&mut passes, &[], &ordered, None).unwrap();
    reconcile_loads(&mut passes);

    assert_eq!(
        passes
            .iter()
            .map(PassDeclaration::entry)
            .collect::<Vec<_>>(),
        [
            PassEntry::new(PassSlot::Opaque),
            reflections.entry(),
            PassEntry::new(PassSlot::ScreenSpaceAfterTransparent),
            particles().entry(),
        ]
    );
    let last = passes.last().unwrap();
    let color = last.color.as_ref().unwrap();
    assert_eq!(color.resource, ResourceRef::new("scene color"));
    assert_eq!(
        color.load,
        AttachmentLoad::Load,
        "it draws over the lit colour"
    );
    let depth = last.depth.as_ref().unwrap();
    assert_eq!(depth.resource, SCENE_DEPTH);
    assert!(depth.read_only);
    assert_eq!(depth.load, AttachmentLoad::Load);
    let features = [FeatureDeclaration {
        passes: declared.to_vec(),
        effects: Vec::new(),
    }];
    assert_eq!(
        validate_frame(&passes, &features, &[]),
        Ok(()),
        "sampling a depth the pass attaches read-only is no hazard"
    );

    let state = target(&passes, particles().entry()).render_state(raster());
    assert_eq!(
        state.colors.len(),
        1,
        "one colour state, for the frame colour the pass blends over"
    );
    let test = state.depth.unwrap();
    assert_eq!(test.test, CompareFunction::LessEqual);
    assert!(!test.write);
}

#[test]
fn a_frame_without_opaque_has_no_place_before_post() {
    let mut passes = vec![prepass()];
    assert_eq!(
        ordinary_targets().plan_pass(
            &particles(),
            &mut passes,
            &mut PlanningViews::new(&mut Vec::new())
        ),
        Err(FrameError::MissingPass(PassEntry::new(PassSlot::Opaque)))
    );
    assert_eq!(passes.len(), 1, "nothing was planned");
}

#[test]
fn the_depth_prefix_feature_cannot_plan_before_post() {
    let targets = GameTargets::for_depth_prefix(Arc::new(TargetStore::default()));
    let mut passes = vec![prepass(), opaque(AttachmentLoad::Load)];
    assert!(matches!(
        targets.plan_pass(
            &particles(),
            &mut passes,
            &mut PlanningViews::new(&mut Vec::new())
        ),
        Err(FrameError::UnsupportedEffect(_))
    ));
    assert_eq!(passes.len(), 2, "nothing was planned");
}

#[test]
fn a_pass_that_writes_the_frame_depth_cannot_sample_it() {
    let targets = ordinary_targets();
    let writer = GamePassSpec::new(game_id("depth writer", 0))
        .at(FrameState::UnderOpaque)
        .writing([ColorOutput::Frame])
        .with_depth(DepthAccess::ReadWrite)
        .sampling_frame([SCENE_DEPTH]);
    let mut passes = vec![opaque(AttachmentLoad::ClearDepth(1.0))];
    assert_eq!(
        targets.plan_pass(
            &writer,
            &mut passes,
            &mut PlanningViews::new(&mut Vec::new())
        ),
        Err(FrameError::AttachmentHazard(SCENE_DEPTH))
    );
    assert_eq!(passes.len(), 1, "nothing was planned");

    let tester = GamePassSpec {
        depth: Some(DepthAccess::ReadOnly),
        depth_target: None,
        ..writer
    };
    let planned = targets
        .plan_pass(
            &tester,
            &mut passes,
            &mut PlanningViews::new(&mut Vec::new()),
        )
        .unwrap();
    assert_eq!(
        planned.reads,
        [SCENE_DEPTH],
        "a read-only pass may name the depth among its frame reads"
    );
}

#[test]
fn only_a_pass_planned_to_sample_the_depth_reads_it() {
    let targets = ordinary_targets();
    let mut passes = vec![opaque(AttachmentLoad::ClearDepth(1.0))];
    let tester = GamePassSpec::new(BEFORE_POST)
        .at(FrameState::Final)
        .writing([ColorOutput::Frame])
        .with_depth(DepthAccess::ReadOnly);
    let planned = targets
        .plan_pass(
            &tester,
            &mut passes,
            &mut PlanningViews::new(&mut Vec::new()),
        )
        .unwrap();
    assert!(planned.reads.is_empty());
    assert!(passes[1].depth.as_ref().unwrap().read_only);
}

fn auxiliary() -> PassDeclaration {
    let mut pass = opaque(AttachmentLoad::ClearDepth(1.0));
    pass.occurrence = 1;
    pass.color.as_mut().unwrap().resource = ResourceRef::new("auxiliary colour");
    pass.depth.as_mut().unwrap().resource = ResourceRef::new("auxiliary depth");
    pass
}

fn plan_particles(
    targets: &GameTargets,
    passes: &mut Vec<PassDeclaration>,
) -> Result<worldrunner_render_post::FeaturePass, FrameError> {
    targets.plan_pass(
        &particles(),
        passes,
        &mut PlanningViews::new(&mut Vec::new()),
    )
}

#[test]
fn auxiliary_first_keeps_the_scene_attachments_and_sampled_depth_across_frames() {
    let targets = ordinary_targets();
    let mut stock = opaque(AttachmentLoad::ClearDepth(1.0));
    for depth in [SCENE_DEPTH, ResourceRef::new("replacement depth")] {
        stock.depth.as_mut().unwrap().resource = depth;
        let mut passes = vec![auxiliary(), stock.clone()];
        let planned = plan_particles(&targets, &mut passes).unwrap();
        assert_eq!(passes[..2], [auxiliary(), stock.clone()]);
        assert_eq!(passes[2].color, stock.color);
        assert_eq!(passes[2].depth.as_ref().unwrap().resource, depth);
        assert!(passes[2].depth.as_ref().unwrap().read_only);
        assert_eq!(planned.reads, [depth]);
    }
    assert_eq!(targets.plan_computations(), 2);
}

#[test]
fn a_cached_pass_still_requires_matching_stock_alpha_attachments() {
    let targets = ordinary_targets();
    let stock = opaque(AttachmentLoad::ClearDepth(1.0));
    let mut alpha = stock.clone();
    alpha.slot = PassEntry::STOCK_MESH_ALPHA.slot();
    alpha.occurrence = PassEntry::STOCK_MESH_ALPHA.occurrence();
    let mut passes = vec![auxiliary(), stock, alpha];
    plan_particles(&targets, &mut passes).unwrap();
    passes.pop();
    passes[2].color.as_mut().unwrap().resource = ResourceRef::new("other colour");
    assert_eq!(
        plan_particles(&targets, &mut passes),
        Err(FrameError::AttachmentContract(PassEntry::new(
            PassSlot::Opaque
        )))
    );
    assert_eq!(passes.len(), 3);
    assert_eq!(targets.plan_computations(), 1);
}

#[test]
fn custom_opaque_must_be_unambiguous() {
    let targets = ordinary_targets();
    let mut passes = vec![auxiliary()];
    let planned = plan_particles(&targets, &mut passes).unwrap();
    assert_eq!(planned.reads, [ResourceRef::new("auxiliary depth")]);
    passes[1] = opaque(AttachmentLoad::ClearDepth(1.0));
    passes[1].occurrence = 2;
    assert_eq!(
        plan_particles(&targets, &mut passes),
        Err(FrameError::MissingPass(PassEntry::new(PassSlot::Opaque)))
    );
    assert_eq!(passes.len(), 2);
}

#[test]
fn only_the_selected_opaques_depth_counts_as_shared_with_the_prepass() {
    use super::super::prepass_writes_frame_depth;
    let mut passes = [prepass(), auxiliary(), opaque(AttachmentLoad::Load)];
    assert!(prepass_writes_frame_depth(&passes));
    passes[0].depth.as_mut().unwrap().resource = ResourceRef::new("auxiliary depth");
    assert!(!prepass_writes_frame_depth(&passes));
}
