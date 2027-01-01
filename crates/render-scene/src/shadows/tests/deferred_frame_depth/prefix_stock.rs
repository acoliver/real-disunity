//! Shared routes in frames that encode the depth prefix separately, without shadows.
use super::super::deferred_gbuffer::{ALBEDO, read_rgba8};
use super::super::deferred_lighting::lit_route;
use super::super::deferred_prefix_writer::{Fixture, resized};
use super::super::*;
use crate::compositor::{
    ColorDepth, ColorOutput, FrameRenderer, GameBuild, GameFeatureFactory, GamePassSpec,
    GamePasses, GameTargets, PrefixContribution, PrefixScene, StockDepthPrefix, TargetDeclaration,
    TargetExtent, plan_trace,
};
use crate::frame::metadata::FrameProduct;
use crate::scene_metadata::EXECUTED_PASSES;
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};
use worldrunner_render_post::{
    BuildContext, DrawContext, DrawRecord, FeatureDeclaration, FrameEntries, FrameError,
    FrameFeature, FramePlan, GameFeatureId, GamePassId, PassDeclaration, PassEntry, PlanningViews,
    PrepareContext, PreparedFeature,
};

const REFUSING_TARGET: &str = "refusing target";

struct Stock {
    context: GpuContext,
    pipelines: crate::renderer::ScenePipelines,
    gpu: crate::draw::SceneGpu,
    scheduler: FrameRenderer,
    frame: crate::frame::FrameUniform,
}

impl Stock {
    fn new(shared: bool) -> Self {
        Self::drawing(
            &super::super::declared_casters::declared_scene(),
            &super::super::declared_casters::programs(0),
            route(shared),
        )
    }

    fn drawing(
        scene: &RenderScene,
        programs: &crate::object::GameMaterialPrograms,
        route: crate::draw::DeferredRoute,
    ) -> Self {
        let context = super::super::context();
        let source = super::super::shadowed_capture::with_prepass(scene);
        let pipelines = crate::renderer::ScenePipelines::new(
            context.device(),
            crate::renderer::ScenePipelineOptions {
                ssao: true,
                ..crate::renderer::ScenePipelineOptions::new(OffscreenTarget::SCENE_FORMAT, 1)
            },
        )
        .unwrap();
        let mut gpu = crate::test_support::upload_scene(
            context.device(),
            context.submission(),
            &source,
            &pipelines,
        )
        .unwrap();
        gpu.set_game_material_programs(programs).unwrap();
        gpu.set_deferred_route(Some(route));
        let view = super::super::view();
        let mut scheduler = super::super::shadowed_capture::frame(&context, &source, &view);
        gpu.register_deferred_route(&mut scheduler);
        let frame = crate::frame::FrameUniform::new(&view, source.effects()).unwrap();
        Self {
            context,
            pipelines,
            gpu,
            scheduler,
            frame,
        }
    }

    fn prefix(&mut self) -> Result<StockDepthPrefix, FrameError> {
        self.scheduler.stock_depth_prefix(
            self.context.device(),
            PrefixScene {
                gpu: &mut self.gpu,
                pipelines: &self.pipelines,
            },
        )
    }

    /// Draws a frame, with `prefix` encoded separately before the rest when there is one.
    fn draw(&mut self, prefix: Option<&StockDepthPrefix>) -> Result<(), FrameError> {
        plan_trace::take();
        EXECUTED_PASSES.with_borrow_mut(Vec::clear);
        let device = self.context.device();
        let targets = self.scheduler.targets();
        let color =
            AttachmentView::new(ResourceRef::new("scene color"), targets.scene().texture())?;
        let depth =
            AttachmentView::new(ResourceRef::new("scene depth"), targets.depth().texture())?;
        let mut encoder = self.context.submission().begin(device).unwrap();
        if let Some(prefix) = prefix {
            let contribution = PrefixContribution {
                plan: &FramePlan {
                    entries: FrameEntries::Declared(&[]),
                    views: &[],
                    requested: &[],
                },
                features: &mut [],
            };
            let scene = PrefixScene {
                gpu: &mut self.gpu,
                pipelines: &self.pipelines,
            };
            prefix.encode(
                &mut self.scheduler,
                device,
                &mut encoder,
                scene,
                self.frame,
                contribution,
            )?;
        }
        self.scheduler.encoding().encode_scene(
            device,
            &mut encoder,
            PrefixScene {
                gpu: &mut self.gpu,
                pipelines: &self.pipelines,
            },
            ColorDepth {
                color: &color,
                depth: &depth,
            },
            self.frame,
        )?;
        encoder.finish().submit().unwrap().index().unwrap();
        Ok(())
    }

    fn albedo(&self) -> wgpu::Texture {
        self.gpu.route_texture("albedo").expect("route albedo")
    }

    /// The planned G-buffer must attach the prepass depth texture and no depth of its own.
    fn assert_borrows_prepass_depth(&self, prefix: &StockDepthPrefix) {
        let plan = prefix.plan();
        let passes = plan.entries.declared();
        let gbuffers: Vec<_> = passes
            .iter()
            .filter(|pass| pass.slot == PassSlot::DeferredGbuffer)
            .collect();
        assert_eq!(gbuffers.len(), 1, "the prefix must plan one G-buffer");
        assert!(
            gbuffers[0].color.is_some(),
            "the G-buffer must have colours"
        );
        let depth = gbuffers[0].depth.as_ref().expect("G-buffer depth");
        let view = plan
            .views
            .iter()
            .find(|view| view.resource() == depth.resource)
            .expect("G-buffer depth view");
        assert_eq!(
            view.texture(),
            &self.scheduler.ssao.as_ref().unwrap().depth,
            "the G-buffer must attach the prepass depth"
        );
        assert!(
            plan.views
                .iter()
                .all(|view| view.resource().name != "deferred G-buffer depth"),
            "a shared route must not have a private depth"
        );
    }

    fn assert_drawn(&self, split: bool, label: &str) {
        let plans = plan_trace::take();
        assert_eq!(
            plans.iter().any(|plan| plan.prefix),
            split,
            "{label}: only a split frame submits a prefix plan"
        );
        for plan in &plans {
            for slot in ["DepthNormalPrepass#0 ", "DeferredGbuffer#0 "] {
                assert!(
                    plan.passes.iter().any(|pass| pass.starts_with(slot)),
                    "{label}: every plan must list {slot}: {plan:?}"
                );
            }
        }
        let executed = EXECUTED_PASSES.with_borrow_mut(std::mem::take);
        for slot in [PassSlot::DepthNormalPrepass, PassSlot::DeferredGbuffer] {
            assert_eq!(
                executed.iter().filter(|&&seen| seen == slot).count(),
                1,
                "{label}: {slot:?} must draw exactly once"
            );
        }
        assert!(
            read_rgba8(&self.context, &self.albedo()).contains(&ALBEDO),
            "{label}: the route must hold the meshes' albedo"
        );
    }

    /// `stale` must be refused with `expected` before any pass runs, and a new prefix must draw.
    fn assert_refused(&mut self, stale: &StockDepthPrefix, expected: &FrameError) {
        let refused = self.draw(Some(stale));
        assert_eq!(
            refused.as_ref().err(),
            Some(expected),
            "a stale prefix must be refused for its own reason"
        );
        assert!(
            EXECUTED_PASSES.with_borrow(Vec::is_empty),
            "a refused prefix must not run a pass"
        );
        let fresh = self.prefix().expect("a new prefix after the refusal");
        let drawn = self.draw(Some(&fresh));
        assert!(drawn.is_ok(), "a new prefix must draw: {drawn:?}");
        self.assert_drawn(true, "after the refusal");
    }
}

fn route(shared: bool) -> crate::draw::DeferredRoute {
    if shared {
        lit_route().with_frame_depth()
    } else {
        lit_route()
    }
}

fn missing_gbuffer() -> FrameError {
    FrameError::MissingPass(PassEntry::new(PassSlot::DeferredGbuffer))
}

#[test]
fn frame_depth_fitting_only_draws_shared_route_and_resizes() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let mut fixture = Fixture::shared(false);
    for (view, label) in [(super::super::view(), "first"), (resized(), "resized")] {
        let result = fixture.frame_result(&view, false);
        assert!(
            result.is_ok(),
            "fitting-only shared route must render: {label}: {:?}",
            result.err()
        );
        assert!(
            result.unwrap().0.contains(&ALBEDO),
            "{label}: a frame without a game factory must draw the route"
        );
    }
}

#[test]
fn frame_depth_stock_prefix_draws_the_normals_writer() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let mut stock = Stock::new(true);
    let enabled = Arc::new(AtomicBool::new(true));
    let checked = Arc::new(AtomicBool::new(false));
    super::normals::install(
        &mut stock.scheduler,
        &stock.context,
        super::normals::Kind::Normals,
        [&enabled, &checked, &enabled],
    );
    let prefix = stock.prefix().expect("shared stock prefix must be planned");
    stock.assert_borrows_prepass_depth(&prefix);
    let drawn = stock.draw(Some(&prefix));
    assert!(drawn.is_ok(), "split frame must draw: {drawn:?}");
    assert!(
        checked.load(Ordering::SeqCst),
        "the ordinary feature must have checked the frame's reads"
    );
    stock.assert_drawn(true, "normals writer");
    let normals = super::normals::normals(&stock.context, &stock.scheduler);
    let albedo = read_rgba8(&stock.context, &stock.albedo());
    for (index, _) in albedo.iter().enumerate().filter(|(_, p)| **p == ALBEDO) {
        assert_eq!(
            &normals[index * 8..index * 8 + 8],
            &[0, 0, 0, 0, 0, 60, 0, 60],
            "the writer's +Z normal must be kept at {index}"
        );
    }
}

#[test]
fn frame_depth_stock_prefix_refuses_another_size() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let mut stock = Stock::new(true);
    let stale = stock.prefix().expect("shared stock prefix must be planned");
    let [width, height] = stock.scheduler.targets().config().size;
    let resized = stock
        .scheduler
        .resize(stock.context.device(), [width / 2, height / 2]);
    assert!(resized.is_ok(), "the renderer must resize: {resized:?}");
    let expected = stock.scheduler.ssao.as_ref().unwrap().depth_resource();
    let targets = stock.albedo();
    let refused = stock.draw(Some(&stale));
    assert_eq!(
        refused.err(),
        Some(FrameError::AttachmentView(expected)),
        "a prefix of another size must be refused"
    );
    assert!(
        EXECUTED_PASSES.with_borrow(Vec::is_empty),
        "a refused prefix must not run a pass"
    );
    assert!(
        plan_trace::take().is_empty(),
        "a refused prefix must not submit a plan"
    );
    assert_eq!(targets, stock.albedo(), "a refusal must keep the targets");
}

#[test]
fn frame_depth_stock_prefix_then_whole_frame() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let mut stock = Stock::new(true);
    let prefix = stock.prefix().expect("shared stock prefix must be planned");
    let split = stock.draw(Some(&prefix));
    assert!(split.is_ok(), "split frame must draw: {split:?}");
    stock.assert_drawn(true, "split frame");
    let whole = stock.draw(None);
    assert!(whole.is_ok(), "whole frame must draw: {whole:?}");
    stock.assert_drawn(false, "whole frame after a split frame");
}

#[test]
fn frame_depth_stock_prefix_keeps_its_group_count_through_the_colour_pass() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let mut stock = Stock::drawing(
        &super::super::declared_casters::declared_scene_without_declared_placements(),
        &super::super::deferred_gbuffer::groups::registered_group_program(),
        route(true),
    );
    let prefix = stock.prefix().expect("shared stock prefix must be planned");
    for (prefix, label) in [(Some(&prefix), "split"), (None, "whole")] {
        let drawn = stock.draw(prefix);
        assert!(drawn.is_ok(), "{label} frame must draw: {drawn:?}");
        assert_eq!(
            plan_trace::take().iter().any(|plan| plan.prefix),
            prefix.is_some(),
            "{label}: only a split frame submits a prefix plan"
        );
        assert_eq!(
            stock.gpu.statistics().passes.gbuffer_groups,
            crate::draw::DrawCount {
                calls: 1,
                instances: 2
            },
            "{label}"
        );
    }
}

#[test]
fn frame_depth_stock_prefix_refuses_a_route_made_private() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let mut stock = Stock::new(true);
    let stale = stock.prefix().expect("shared stock prefix must be planned");
    stock.gpu.set_deferred_route(Some(route(false)));
    let refused = stock.draw(Some(&stale));
    assert_eq!(
        refused.err(),
        Some(missing_gbuffer()),
        "a prefix that lists the G-buffer must be refused for a private route"
    );
    assert!(
        EXECUTED_PASSES.with_borrow(Vec::is_empty),
        "a refused prefix must not run a pass"
    );
}

#[test]
fn frame_depth_stock_prefix_refuses_a_route_made_shared() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let mut stock = Stock::new(false);
    let stale = stock.prefix().expect("private stock prefix");
    stock.gpu.set_deferred_route(Some(route(true)));
    stock.assert_refused(&stale, &missing_gbuffer());
}

#[test]
fn frame_depth_stock_prefix_refuses_replaced_depth() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let mut stock = Stock::new(true);
    let stale = stock.prefix().expect("shared stock prefix must be planned");
    let depth = |stock: &Stock| stock.scheduler.ssao.as_ref().unwrap().depth.clone();
    let before = depth(&stock);
    stock
        .scheduler
        .independent_depth_for_test(stock.context.device());
    assert_ne!(before, depth(&stock), "the prepass depth must be replaced");
    let expected = FrameError::AttachmentView(FrameProduct::prepass_depth().resource());
    stock.assert_refused(&stale, &expected);
}

#[test]
fn frame_depth_stock_prefix_refuses_replaced_targets() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let mut stock = Stock::new(true);
    let stale = stock.prefix().expect("shared stock prefix must be planned");
    let before = stock.albedo();
    stock.gpu.set_deferred_route(Some(route(true)));
    let _ = stock.prefix().expect("prefix with new targets");
    assert_ne!(before, stock.albedo(), "the route targets must be replaced");
    let expected = FrameError::AttachmentView(ResourceRef::new("albedo"));
    stock.assert_refused(&stale, &expected);
}

/// A game whose depth-prefix feature refuses to prepare while `refuse` is set, then clears it.
#[derive(Clone)]
struct RefusesOnce(Arc<AtomicBool>);

impl GameFeatureFactory for RefusesOnce {
    fn name(&self) -> &'static str {
        "refuses once"
    }
    fn targets(&self, _frame: &worldrunner_render_post::FrameConfig) -> Vec<TargetDeclaration> {
        vec![TargetDeclaration::new(
            REFUSING_TARGET,
            wgpu::TextureFormat::Rgba8Unorm,
            TargetExtent::Frame,
        )]
    }
    fn build(&self, context: &GameBuild<'_>) -> Result<Box<dyn FrameFeature>, FrameError> {
        Ok(Box::new(RefusingFeature {
            targets: context.targets.clone(),
            refuse: None,
        }))
    }
    fn build_depth_prefix(
        &self,
        context: &GameBuild<'_>,
    ) -> Result<Option<Box<dyn FrameFeature>>, FrameError> {
        Ok(Some(Box::new(RefusingFeature {
            targets: context.targets.clone(),
            refuse: Some(self.0.clone()),
        })))
    }
}

/// The prefix feature has `refuse`; the ordinary feature plans nothing.
#[derive(Clone)]
struct RefusingFeature {
    targets: GameTargets,
    refuse: Option<Arc<AtomicBool>>,
}

impl FrameFeature for RefusingFeature {
    fn declare(&self) -> FeatureDeclaration {
        FeatureDeclaration {
            passes: Vec::new(),
            effects: Vec::new(),
        }
    }
    fn plan(
        &self,
        passes: &mut Vec<PassDeclaration>,
        views: &mut PlanningViews<'_>,
    ) -> Result<FeatureDeclaration, FrameError> {
        let mut declaration = self.declare();
        let prepass = passes
            .iter()
            .any(|pass| pass.slot == PassSlot::DepthNormalPrepass);
        if self.refuse.is_some() && prepass {
            let spec = GamePassSpec::new(GamePassId {
                feature: GameFeatureId::new("prefix-stock"),
                pass: "refusing-prefix-write",
                index: 0,
            })
            .writing([ColorOutput::Target(ResourceRef::new(REFUSING_TARGET))]);
            declaration
                .passes
                .push(self.targets.plan_pass(&spec, passes, views)?);
        }
        Ok(declaration)
    }
    fn build(&self, _: &BuildContext<'_>) -> Result<Box<dyn PreparedFeature>, FrameError> {
        Ok(Box::new(self.clone()))
    }
}

impl PreparedFeature for RefusingFeature {
    fn prepare(&mut self, _: &mut PrepareContext<'_>) -> Result<(), FrameError> {
        match &self.refuse {
            Some(refuse) if refuse.swap(false, Ordering::SeqCst) => Err(refusal()),
            _ => Ok(()),
        }
    }
    fn draw(&self, _: &DrawContext, _: &mut wgpu::RenderPass<'_>) -> DrawRecord {
        DrawRecord::none()
    }
}

fn refusal() -> FrameError {
    FrameError::FeaturePreparation {
        feature: "refuses once",
        reason: "asked to refuse".to_owned(),
    }
}

#[test]
fn frame_depth_stock_prefix_retries_after_a_refused_prepare() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let mut stock = Stock::new(true);
    let refuse = Arc::new(AtomicBool::new(true));
    GamePasses::new()
        .with(Arc::new(RefusesOnce(refuse.clone())))
        .install(&mut stock.scheduler, &stock.context, None)
        .unwrap();
    let prefix = stock.prefix().expect("shared stock prefix must be planned");
    let refused = stock.draw(Some(&prefix));
    assert_eq!(
        refused.err(),
        Some(refusal()),
        "the first frame must return the feature's refusal"
    );
    assert!(
        !refuse.load(Ordering::SeqCst),
        "the prefix feature must have been asked to prepare"
    );
    let retried = stock.draw(Some(&prefix));
    assert!(retried.is_ok(), "the retry must draw: {retried:?}");
    stock.assert_drawn(true, "retry");
}
