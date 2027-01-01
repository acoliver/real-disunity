//! The rules of the game's passes after the depth prepass: which feature plans them, which
//! attachments they take, and when their depth is the frame's.
use super::super::{
    ColorOutput, DepthAccess, GamePassSpec, GameTargets, TargetDeclaration, TargetExtent,
    TargetStore, prepass_writes_frame_depth,
};
use super::{
    AttachmentLoad, COLOR, PassEntry, PassSlot, ResourceRef, SIZE, opaque, prepass, raster,
};
use crate::compositor::forward_order::forward_order;
use crate::compositor::order_memo::OrderMemo;
use std::sync::Arc;
use wgpu::CompareFunction;
use worldrunner_render_post::FrameError;
use worldrunner_render_post::PassDeclaration;
use worldrunner_render_post::PlanningViews;
use worldrunner_render_post::{FrameState, GameFeatureId, GameOrder, GamePassId, GraphError};

#[test]
fn frame_depth_prefix_writer_uses_shared_targets() {
    let spec = GamePassSpec::new(AFTER_PREPASS)
        .writing([normals()])
        .with_depth(DepthAccess::ReadWrite);
    let passes = plan(&prefix_targets(), &spec).expect("prefix route writer plan");
    let game = passes
        .iter()
        .find(|pass| pass.slot == PassSlot::Game(AFTER_PREPASS))
        .expect("prefix game entry");
    let prepass = passes
        .iter()
        .find(|pass| pass.slot == PassSlot::DepthNormalPrepass)
        .expect("prefix prepass entry");
    assert_eq!(
        game.color.as_ref().expect("game colour").resource,
        prepass.color.as_ref().expect("prepass normals").resource,
        "prefix writer must target prepass normals"
    );
    assert_eq!(
        game.color.as_ref().expect("game colour").load,
        AttachmentLoad::Load,
        "prefix writer must load prepass normals"
    );
    assert_eq!(
        game.depth.as_ref().expect("game depth").resource,
        prepass.depth.as_ref().expect("prepass depth").resource,
        "prefix writer must use prepass depth"
    );
    assert_eq!(
        game.depth.as_ref().expect("game depth").load,
        AttachmentLoad::Load,
        "prefix writer must load prepass depth"
    );
    assert_eq!(
        passes[1].entry(),
        PassEntry::new(PassSlot::Opaque),
        "Opaque must follow the prepass"
    );
}

#[test]
fn frame_depth_prefix_writer_is_rejected_by_ordinary_targets() {
    let spec = GamePassSpec::new(AFTER_PREPASS)
        .writing([normals()])
        .with_depth(DepthAccess::ReadWrite);
    let result = plan(&ordinary_targets(), &spec);
    assert!(
        matches!(result, Err(FrameError::AttachmentView(resource)) if resource == ResourceRef::new("prepass normals")),
        "ordinary targets must refuse the unavailable prepass normals"
    );
}

const PREFIX_FEATURE: GameFeatureId = GameFeatureId::new("prefix-tests");
const ROUTE_FEATURE: GameFeatureId = GameFeatureId::new("route-tests");
const SECOND_PREFIX_FEATURE: GameFeatureId = GameFeatureId::new("second-prefix-tests");
const AFTER_PREPASS: GamePassId = GamePassId {
    feature: PREFIX_FEATURE,
    pass: "normals-refine",
    index: 0,
};
const PREFIX_WRITER: GamePassId = GamePassId {
    feature: PREFIX_FEATURE,
    pass: "target-layer",
    index: 0,
};
const ORDINARY_WRITER: GamePassId = GamePassId {
    feature: PREFIX_FEATURE,
    pass: "ordinary-target",
    index: 0,
};
const AFTER_GBUFFER: GamePassId = GamePassId {
    feature: ROUTE_FEATURE,
    pass: "route-overlay",
    index: 0,
};

fn normals() -> ColorOutput {
    ColorOutput::Prepass(ResourceRef::new("prepass normals"))
}

fn prefix_targets() -> GameTargets {
    GameTargets::for_depth_prefix(Arc::new(TargetStore::default()))
}

fn ordinary_targets() -> GameTargets {
    GameTargets::new(Arc::new(TargetStore::default()))
}

fn plan(
    targets: &GameTargets,
    spec: &GamePassSpec,
) -> Result<Vec<worldrunner_render_post::PassDeclaration>, FrameError> {
    let mut passes = vec![prepass(), opaque(AttachmentLoad::Load)];
    targets.plan_pass(spec, &mut passes, &mut PlanningViews::new(&mut Vec::new()))?;
    Ok(passes)
}

#[test]
fn a_pass_after_the_prepass_loads_and_writes_the_prepass_normals_and_depth() {
    let spec = GamePassSpec::new(AFTER_PREPASS)
        .writing([normals()])
        .with_depth(DepthAccess::ReadWrite);
    let passes = plan(&prefix_targets(), &spec).unwrap();
    let game = &passes[2];
    let color = game.color.as_ref().unwrap();
    let source = passes[0].color.as_ref().unwrap();
    assert_eq!(color.resource, source.resource);
    assert_eq!(
        (color.format, color.size, color.samples),
        (source.format, source.size, source.samples)
    );
    assert_eq!(color.load, AttachmentLoad::Load);
    assert_eq!(color.store, wgpu::StoreOp::Store);
    let depth = game.depth.as_ref().unwrap();
    assert_eq!(depth.resource, passes[0].depth.as_ref().unwrap().resource);
    assert_eq!(depth.load, AttachmentLoad::Load);
    assert!(!depth.read_only);
    let state = super::target(&passes, spec.entry()).render_state(raster());
    let test = state.depth.unwrap();
    assert_eq!(test.test, CompareFunction::LessEqual);
    assert!(test.write);
    assert!(
        state.stencil.is_none(),
        "only the stock prepass marks reuse"
    );
}

#[test]
fn a_prepass_product_the_frame_lacks_is_refused_by_its_name() {
    let material = ResourceRef::new("reflection material");
    let spec = GamePassSpec::new(AFTER_PREPASS).writing([ColorOutput::Prepass(material)]);
    assert_eq!(
        plan(&prefix_targets(), &spec),
        Err(FrameError::AttachmentView(material))
    );
}

fn prepass_with_material() -> worldrunner_render_post::PassDeclaration {
    let mut pass = prepass();
    pass.additional_colors.push(super::attachment(
        "reflection material",
        wgpu::TextureFormat::Rgba16Float,
        super::clear_color(),
        false,
    ));
    pass
}

fn plan_material(
    targets: &GameTargets,
    passes: &mut Vec<worldrunner_render_post::PassDeclaration>,
) -> Result<(), FrameError> {
    let material = ResourceRef::new("reflection material");
    let spec =
        GamePassSpec::new(AFTER_PREPASS).writing([normals(), ColorOutput::Prepass(material)]);
    targets.plan_pass(&spec, passes, &mut PlanningViews::new(&mut Vec::new()))?;
    Ok(())
}

#[test]
fn a_cached_prefix_tracks_the_secondary_material_attachment() {
    let targets = prefix_targets();
    let mut passes = vec![prepass_with_material(), opaque(AttachmentLoad::Load)];
    for (format, size, computations) in [
        (wgpu::TextureFormat::Rgba16Float, [8, 8], 1),
        (wgpu::TextureFormat::Rgba16Float, [8, 8], 1),
        (wgpu::TextureFormat::Rgba32Float, [8, 8], 2),
        (wgpu::TextureFormat::Rgba32Float, [16, 16], 3),
    ] {
        let material = &mut passes[0].additional_colors[0];
        material.format = format;
        material.size = size;
        plan_material(&targets, &mut passes).unwrap();
        let game = passes.pop().unwrap();
        let output = &game.additional_colors[0];
        assert_eq!((output.format, output.size), (format, size));
        assert_eq!(targets.plan_computations(), computations);
    }
}

#[test]
fn a_cached_prefix_cannot_restore_a_missing_material_output() {
    let targets = prefix_targets();
    let mut passes = vec![prepass_with_material(), opaque(AttachmentLoad::Load)];
    plan_material(&targets, &mut passes).unwrap();
    passes.pop();
    let material = passes[0].additional_colors.pop().unwrap();
    assert_eq!(
        plan_material(&targets, &mut passes),
        Err(FrameError::AttachmentView(material.resource))
    );
    assert_eq!(passes.len(), 2);
}

#[test]
fn a_frame_without_a_depth_prepass_refuses_the_place() {
    let spec = GamePassSpec::new(AFTER_PREPASS).with_depth(DepthAccess::ReadWrite);
    let mut passes = vec![opaque(AttachmentLoad::ClearDepth(1.0))];
    assert_eq!(
        prefix_targets().plan_pass(&spec, &mut passes, &mut PlanningViews::new(&mut Vec::new())),
        Err(FrameError::MissingPass(PassEntry::new(
            PassSlot::DepthNormalPrepass
        )))
    );
}

#[test]
fn only_the_depth_prefix_feature_plans_the_place_and_only_that_place() {
    let after = GamePassSpec::new(AFTER_PREPASS).with_depth(DepthAccess::ReadWrite);
    let mut ordinary = vec![prepass(), opaque(AttachmentLoad::Load)];
    ordinary_targets()
        .plan_pass(
            &after,
            &mut ordinary,
            &mut PlanningViews::new(&mut Vec::new()),
        )
        .unwrap();
    assert_eq!(
        forward_order(&mut ordinary, &[], &[], None),
        Err(FrameError::from(GraphError::MissingState(AFTER_PREPASS)))
    );
    let before = GamePassSpec::new(ORDINARY_WRITER)
        .at(FrameState::UnderOpaque)
        .with_depth(DepthAccess::ReadWrite);
    let mut prefix = vec![prepass(), opaque(AttachmentLoad::Load)];
    prefix_targets()
        .plan_pass(
            &before,
            &mut prefix,
            &mut PlanningViews::new(&mut Vec::new()),
        )
        .unwrap();
    assert_eq!(
        forward_order(&mut prefix, &[], &[], None),
        Err(FrameError::from(GraphError::StateInPrefix(ORDINARY_WRITER)))
    );
    assert!(plan(&ordinary_targets(), &before).is_ok());
    let over_gbuffer = GamePassSpec::new(AFTER_PREPASS).over_stock_gbuffer();
    assert_eq!(
        plan(&ordinary_targets(), &over_gbuffer),
        Err(FrameError::UnsupportedEffect(
            "over_stock_gbuffer requires a depth-prefix pass"
        ))
    );
}

#[test]
fn prepass_products_are_written_only_after_the_prepass_and_the_colour_only_later() {
    let products_late = GamePassSpec::new(ORDINARY_WRITER)
        .at(FrameState::UnderOpaque)
        .writing([normals()]);
    assert!(matches!(
        plan(&ordinary_targets(), &products_late),
        Err(FrameError::AttachmentView(resource)) if resource == ResourceRef::new("prepass normals")
    ));
    let colour_early = GamePassSpec::new(AFTER_PREPASS).writing([ColorOutput::Frame]);
    assert!(matches!(
        plan(&prefix_targets(), &colour_early),
        Err(FrameError::UnsupportedEffect(_))
    ));
}

#[test]
fn the_prepass_writes_the_frame_depth_when_opaque_draws_with_it_reading_or_writing() {
    let shared = [prepass(), opaque(AttachmentLoad::Load)];
    assert!(prepass_writes_frame_depth(&shared));
    let mut testing = opaque(AttachmentLoad::Load);
    testing.depth.as_mut().unwrap().read_only = true;
    assert!(
        prepass_writes_frame_depth(&[prepass(), testing]),
        "an Opaque that only tests the reused prepass depth draws with it"
    );
    let mut own = prepass();
    own.depth.as_mut().unwrap().resource = ResourceRef::new("prepass depth");
    assert!(!prepass_writes_frame_depth(&[
        own,
        opaque(AttachmentLoad::ClearDepth(1.0))
    ]));
    assert!(!prepass_writes_frame_depth(&[opaque(
        AttachmentLoad::ClearDepth(1.0)
    )]));
}

/// A game pass after the prepass that writes one layer of a declared target, as the planner
/// declares it before the prefix is assembled: clearing the layer, loading the prepass depth.
fn target_writer(index: u32) -> worldrunner_render_post::PassDeclaration {
    let id = GamePassId {
        index,
        ..PREFIX_WRITER
    };
    let mut pass = super::game(id);
    pass.game = Some(GameOrder {
        prefix: true,
        over_stock_gbuffer: false,
        state: None,
        reads: Vec::new(),
        over: Vec::new(),
    });
    pass.color = Some(super::attachment(
        "game target",
        wgpu::TextureFormat::Rgba8Unorm,
        super::clear_color(),
        false,
    ));
    pass.depth = Some(super::depth(AttachmentLoad::Load, false));
    pass
}

#[test]
fn prefix_passes_keep_their_feature_list_order_for_a_shared_target() {
    // The prefix's own passes, then the game's in planning order, which is not index order.
    let mut passes = vec![prepass(), target_writer(1), target_writer(0)];
    super::super::place_after_prepass(&mut passes, 1, &[], &mut OrderMemo::default()).unwrap();
    let entries: Vec<_> = passes
        .iter()
        .map(worldrunner_render_post::PassDeclaration::entry)
        .collect();
    assert_eq!(
        entries,
        [
            PassEntry::new(PassSlot::DepthNormalPrepass),
            PassEntry::new(PassSlot::Game(GamePassId {
                index: 1,
                ..PREFIX_WRITER
            })),
            PassEntry::new(PassSlot::Game(PREFIX_WRITER)),
        ]
    );
    assert_eq!(
        worldrunner_render_post::validate_frame(&passes, &[], &[]),
        Ok(())
    );
    let loads = super::loads(&passes);
    assert!(
        matches!(loads[1][0], AttachmentLoad::ClearColor(_)),
        "the first writer clears the target"
    );
    assert_eq!(
        loads[2],
        [AttachmentLoad::Load, AttachmentLoad::Load],
        "the second writer keeps what the first wrote"
    );
}

#[test]
fn prefix_game_passes_without_a_prepass_to_follow_are_refused_by_name() {
    // A feature that declares its own passes can place them without `plan_pass`, which refuses
    // the place when the list has no prepass.
    let mut passes = vec![opaque(AttachmentLoad::ClearDepth(1.0)), target_writer(0)];
    let planned = passes.clone();
    assert_eq!(
        super::super::place_after_prepass(&mut passes, 1, &[], &mut OrderMemo::default()),
        Err(FrameError::MissingPass(PassEntry::new(
            PassSlot::DepthNormalPrepass
        )))
    );
    assert_eq!(
        passes, planned,
        "a refused prefix is left as it was planned"
    );
    let mut stock_only = vec![opaque(AttachmentLoad::ClearDepth(1.0))];
    assert_eq!(
        super::super::place_after_prepass(&mut stock_only, 1, &[], &mut OrderMemo::default()),
        Ok(()),
        "a prefix without game passes needs no prepass"
    );
}

#[test]
fn frame_depth_prefix_interleaves_the_route() {
    let mut gbuffer = target_writer(0);
    gbuffer.slot = PassSlot::DeferredGbuffer;
    gbuffer.game = None;
    let mut after_deferred = target_writer(0);
    after_deferred.slot = PassSlot::Game(AFTER_GBUFFER);
    after_deferred.game = Some(GameOrder {
        prefix: true,
        over_stock_gbuffer: true,
        state: None,
        reads: Vec::new(),
        over: Vec::new(),
    });
    let mut after_depth_1 = target_writer(1);
    after_depth_1.slot = PassSlot::Game(GamePassId {
        index: 1,
        ..PREFIX_WRITER
    });
    let mut after_depth_0 = target_writer(0);
    after_depth_0.slot = PassSlot::Game(PREFIX_WRITER);
    let mut passes = vec![
        prepass(),
        gbuffer,
        PassDeclaration::new(PassSlot::DepthPyramid(0)),
        after_deferred,
        after_depth_1,
        after_depth_0,
    ];
    super::super::place_after_prepass(&mut passes, 3, &[], &mut OrderMemo::default()).unwrap();
    assert_eq!(
        passes
            .iter()
            .map(PassDeclaration::entry)
            .collect::<Vec<_>>(),
        [
            PassEntry::new(PassSlot::DepthNormalPrepass),
            PassEntry::new(PassSlot::Game(GamePassId {
                index: 1,
                ..PREFIX_WRITER
            })),
            PassEntry::new(PassSlot::Game(PREFIX_WRITER)),
            PassEntry::new(PassSlot::DeferredGbuffer),
            PassEntry::new(PassSlot::Game(AFTER_GBUFFER)),
            PassEntry::new(PassSlot::DepthPyramid(0)),
        ],
        "depth-prefix game entries must surround the G-buffer in forward order"
    );
    assert!(
        matches!(
            passes[1].color.as_ref().unwrap().load,
            AttachmentLoad::ClearColor(_)
        ),
        "first after-prepass writer must clear its target"
    );
    assert_eq!(
        passes[2].color.as_ref().unwrap().load,
        AttachmentLoad::Load,
        "later after-prepass writer must load its target"
    );
    assert_eq!(
        passes[4].color.as_ref().unwrap().load,
        AttachmentLoad::Load,
        "after-deferred writer must load the G-buffer target"
    );
    assert_eq!(
        passes[4].depth.as_ref().unwrap().load,
        AttachmentLoad::Load,
        "after-deferred writer must preserve frame depth"
    );
}

#[test]
fn prefix_read_of_an_ordinary_only_product_is_refused_before_its_writer() {
    let resource = ResourceRef::new("ordinary product");
    let mut reader = PassDeclaration::new(PassSlot::Game(AFTER_PREPASS));
    reader.game = Some(GameOrder {
        prefix: true,
        over_stock_gbuffer: false,
        state: None,
        reads: vec![resource],
        over: Vec::new(),
    });
    let mut writer = PassDeclaration::new(PassSlot::Game(ORDINARY_WRITER));
    writer.game = Some(GameOrder {
        prefix: false,
        over_stock_gbuffer: false,
        state: Some(FrameState::Final),
        reads: Vec::new(),
        over: Vec::new(),
    });
    writer.color = Some(super::attachment(
        resource.name,
        wgpu::TextureFormat::Rgba8Unorm,
        super::clear_color(),
        false,
    ));
    let mut passes = vec![
        prepass(),
        PassDeclaration::new(PassSlot::DeferredGbuffer),
        opaque(AttachmentLoad::Load),
        reader,
        writer,
    ];

    let error = forward_order(&mut passes, &[], &[], None).unwrap_err();
    assert_eq!(
        error,
        FrameError::from(GraphError::ReadBeforeWriter {
            reader: worldrunner_render_post::GraphPass::Game(AFTER_PREPASS),
            writer: worldrunner_render_post::GraphPass::Game(ORDINARY_WRITER),
        })
    );
}

#[test]
fn prefix_writers_from_different_features_need_a_declared_order() {
    let shared = ResourceRef::new("shared prefix product");
    let second_id = GamePassId {
        feature: SECOND_PREFIX_FEATURE,
        pass: "shared-product",
        index: 0,
    };
    let mut first = target_writer(0);
    first.color.as_mut().unwrap().resource = shared;
    let mut second = target_writer(0);
    second.slot = PassSlot::Game(second_id);
    second.color.as_mut().unwrap().resource = shared;
    let mut passes = vec![
        prepass(),
        PassDeclaration::new(PassSlot::DeferredGbuffer),
        opaque(AttachmentLoad::Load),
        first,
        second,
    ];

    let error = forward_order(&mut passes, &[], &[], None).unwrap_err();
    assert_eq!(
        error,
        FrameError::from(GraphError::NoOrder {
            first: worldrunner_render_post::GraphPass::Game(PREFIX_WRITER),
            second: worldrunner_render_post::GraphPass::Game(second_id),
        })
    );
}

#[test]
fn read_only_depth_attachment_and_sampled_depth_are_graph_reads() {
    let writer_id = GamePassId {
        feature: ROUTE_FEATURE,
        pass: "depth-writer",
        index: 0,
    };
    // The pass that samples the depth without attaching it writes its own target. Writing the
    // frame's colour would be refused as an unordered write before the read is looked at.
    let output = ResourceRef::new("depth reader output");
    let (device, _queue) = wgpu::Device::noop(&wgpu::DeviceDescriptor::default());
    let targets = GameTargets::new(Arc::new(TargetStore::build(
        &device,
        None,
        &[TargetDeclaration::new(
            output.name,
            COLOR,
            TargetExtent::Fixed(SIZE),
        )],
        SIZE,
    )));
    let reader = GamePassSpec::new(AFTER_PREPASS).at(FrameState::UnderOpaque);
    for reader in [
        reader.clone().with_depth(DepthAccess::ReadOnly),
        reader.clone().with_depth(DepthAccess::ReadOnlySampled),
        reader
            .writing([ColorOutput::Target(output)])
            .sampling_frame([ResourceRef::new("scene depth")]),
    ] {
        let make_plan = |ordered: bool| {
            let mut passes = vec![prepass(), opaque(AttachmentLoad::Load)];
            let writer = GamePassSpec::new(writer_id)
                .at(FrameState::UnderOpaque)
                .with_depth(DepthAccess::ReadWrite);
            targets
                .plan_pass(
                    &writer,
                    &mut passes,
                    &mut PlanningViews::new(&mut Vec::new()),
                )
                .unwrap();
            let mut reader = reader.clone();
            if ordered {
                reader = reader.over(ROUTE_FEATURE);
            }
            targets
                .plan_pass(
                    &reader,
                    &mut passes,
                    &mut PlanningViews::new(&mut Vec::new()),
                )
                .unwrap();
            passes
        };
        let mut unordered = make_plan(false);
        assert!(matches!(
            forward_order(&mut unordered, &[], &[], None),
            Err(FrameError::Graph(error)) if matches!(*error, GraphError::OpenRead { .. })
        ));
        let mut ordered = make_plan(true);
        forward_order(&mut ordered, &[], &[], None).unwrap();
        let writer_position = ordered
            .iter()
            .position(|pass| pass.entry() == PassEntry::new(PassSlot::Game(writer_id)))
            .unwrap();
        let reader_position = ordered
            .iter()
            .position(|pass| pass.entry() == PassEntry::new(PassSlot::Game(AFTER_PREPASS)))
            .unwrap();
        assert!(writer_position < reader_position);
    }
}

#[test]
fn standalone_prefix_and_whole_frame_refuse_the_same_unordered_prefix_writers() {
    let shared = ResourceRef::new("shared prefix product");
    let second_id = GamePassId {
        feature: SECOND_PREFIX_FEATURE,
        pass: "shared-product",
        index: 0,
    };
    let mut first = target_writer(0);
    first.color.as_mut().unwrap().resource = shared;
    let mut second = target_writer(0);
    second.slot = PassSlot::Game(second_id);
    second.color.as_mut().unwrap().resource = shared;
    let expected = FrameError::from(GraphError::NoOrder {
        first: worldrunner_render_post::GraphPass::Game(PREFIX_WRITER),
        second: worldrunner_render_post::GraphPass::Game(second_id),
    });

    let mut standalone = vec![prepass(), first.clone(), second.clone()];
    assert_eq!(
        super::super::place_after_prepass(&mut standalone, 1, &[], &mut OrderMemo::default()),
        Err(expected.clone())
    );
    let mut frame = vec![
        prepass(),
        PassDeclaration::new(PassSlot::DeferredGbuffer),
        opaque(AttachmentLoad::Load),
        first,
        second,
    ];
    assert_eq!(forward_order(&mut frame, &[], &[], None), Err(expected));
}

#[test]
fn a_zero_pass_prefix_leaves_preparation_to_the_completing_frame() {
    let mut passes = vec![prepass()];
    let stock = passes.len();
    super::super::place_after_prepass(&mut passes, stock, &[], &mut OrderMemo::default()).unwrap();
    assert_eq!(passes, [prepass()], "an empty prefix owns no pass entry");
}
