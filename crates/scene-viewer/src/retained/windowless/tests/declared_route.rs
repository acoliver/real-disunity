//! A game whose target shares its name with a target of its deferred route.
use super::{Driver, host};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use worldrunner_render_post::{
    BuildContext, DrawContext, DrawRecord, FeatureDeclaration, FrameError, FrameFeature,
    FrameState, GameFeatureId, GamePassId, PassDeclaration, PlanningViews, PrepareContext,
    PreparedFeature, ResourceRef,
};
use worldrunner_render_scene::compositor::{
    ColorOutput, GameBuild, GameFeatureFactory, GamePassSpec, GamePasses, GameTargets,
    TargetDeclaration, TargetExtent,
};

const ROUTE: &str = "albedo";
const LIT: &str = "game lit";
const FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8Unorm;

struct RouteReader;

impl GameFeatureFactory for RouteReader {
    fn name(&self) -> &'static str {
        "route reader"
    }

    fn targets(&self, _frame: &worldrunner_render_post::FrameConfig) -> Vec<TargetDeclaration> {
        [ROUTE, LIT]
            .map(|name| TargetDeclaration::new(name, FORMAT, TargetExtent::Frame))
            .to_vec()
    }

    fn build(&self, context: &GameBuild<'_>) -> Result<Box<dyn FrameFeature>, FrameError> {
        Ok(Box::new(Reader(context.targets.clone())))
    }
}

struct Reader(GameTargets);

impl FrameFeature for Reader {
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
        let spec = GamePassSpec::new(GamePassId {
            feature: GameFeatureId::new("declared-route"),
            pass: "route-consumer",
            index: 0,
        })
        .at(FrameState::UnderOpaque)
        .writing([ColorOutput::Target(ResourceRef::new(LIT))])
        .reading([ResourceRef::new(ROUTE)]);
        Ok(FeatureDeclaration {
            passes: vec![self.0.plan_pass(&spec, passes, views)?],
            effects: Vec::new(),
        })
    }

    fn build(&self, _: &BuildContext<'_>) -> Result<Box<dyn PreparedFeature>, FrameError> {
        Ok(Box::new(Draws))
    }
}

struct Draws;

impl PreparedFeature for Draws {
    fn prepare(&mut self, _: &mut PrepareContext<'_>) -> Result<(), FrameError> {
        Ok(())
    }

    fn draw(&self, _: &DrawContext, _: &mut wgpu::RenderPass<'_>) -> DrawRecord {
        DrawRecord::none()
    }
}

#[test]
fn the_first_scene_lends_its_route_targets_to_the_game() {
    let mut driver = Driver::default();
    let mut host = host(crate::renderer::retained_tests::source());
    host.options.frame_profile = crate::FrameProfile::Hdr {
        samples: 1,
        tone_map: crate::ToneMap::Reinhard,
    };
    host.options.game = crate::GameRendering {
        passes: GamePasses::new().with(Arc::new(RouteReader)),
        declared: Some(crate::DeclaredRegistration::new(|_context| {
            Ok(crate::DeclaredGameRegistration {
                programs: crate::GameMaterialPrograms::default(),
                route: Some(crate::DeferredRoute::new(vec![(ROUTE, FORMAT)])),
            })
        })),
    };
    let mut run = host.windowless(&mut driver, None).unwrap();
    assert!(run.frame_settled().unwrap());
    run.shutdown().unwrap();
}

#[test]
fn a_replacement_registers_its_declared_route_once() {
    let mut driver = Driver::default();
    let mut run = host(crate::renderer::retained_tests::source())
        .windowless(&mut driver, None)
        .unwrap();
    let registrations = Arc::new(AtomicUsize::new(0));
    let calls = registrations.clone();
    let replacement = crate::SceneContent {
        scene: crate::renderer::retained_tests::source(),
        camera: crate::tests::START_CAMERA,
        game: crate::GameRendering {
            passes: GamePasses::new().with(Arc::new(RouteReader)),
            declared: Some(crate::DeclaredRegistration::new(move |_context| {
                calls.fetch_add(1, Ordering::SeqCst);
                Ok(crate::DeclaredGameRegistration {
                    programs: crate::GameMaterialPrograms::default(),
                    route: Some(crate::DeferredRoute::new(vec![(ROUTE, FORMAT)])),
                })
            })),
        },
        settings: None,
    };
    run.host_mut()
        .apply(crate::RetainedUpdate::ReplaceScene(Box::new(replacement)))
        .unwrap();
    while run.host().ready_generation() != 1 {
        run.frame_settled().unwrap();
        run.with_renderer(|renderer| renderer.drain()).unwrap();
        run.poll_settled().unwrap();
    }
    assert_eq!(registrations.load(Ordering::SeqCst), 1);
    run.shutdown().unwrap();
}
