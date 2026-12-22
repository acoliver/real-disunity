//! A game's depth-prefix pass writes a target of the deferred route, and the route's own G-buffer
//! pass then draws the declared meshes over it, in the frames that encode the prefix separately.
use super::declared_casters::{declared_scene, programs};
use super::deferred_gbuffer::{ALBEDO, read_rgba8};
use super::deferred_lighting::lit_route;
use super::fixture::{effects, settings, view};
use super::*;
use crate::compositor::{
    ColorDepth, ColorOutput, DepthAccess, FrameRenderer, GameBuild, GameFeatureFactory,
    GamePassSpec, GamePasses, GameTargets, PrefixContribution, PrefixScene, TargetDeclaration,
    TargetExtent,
};
use crate::frame::metadata::FrameProduct;
use crate::shadows::sdsm::{AdoptionPolicy, HostFrame, SdsmSettings};
use std::sync::{
    Arc,
    atomic::{AtomicU32, Ordering},
};
use worldrunner_render_post::{
    BuildContext, DrawContext, DrawRecord, FeatureDeclaration, FrameEntries, FrameError,
    FrameFeature, FramePlan, GamePlace, PassDeclaration, PlanningViews, PrepareContext,
    PreparedFeature,
};

const TARGET: &str = "albedo";
/// The game's own target, which its pass before Opaque writes while it reads the route's.
const LIT: &str = "game lit";
const FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8Unorm;
const WRITTEN: [u8; 4] = [0, 255, 0, 255];
const EMPTY: [u8; 4] = [0; 4];

/// Fills the left half of the target as instance 0 and the right half as instance 1.
const HALF_WGSL: &str = "
@vertex fn vs(@builtin(vertex_index) i: u32, @builtin(instance_index) side: u32)
    -> @builtin(position) vec4<f32> {
    let x = array<f32, 6>(0.0, 1.0, 0.0, 0.0, 1.0, 1.0)[i];
    let y = array<f32, 6>(-1.0, -1.0, 1.0, 1.0, -1.0, 1.0)[i];
    return vec4<f32>(x - 1.0 + f32(side), y, 0.5, 1.0);
}
@fragment fn fs() -> @location(0) vec4<f32> { return vec4<f32>(0.0, 1.0, 0.0, 1.0); }
";

/// A game whose depth-prefix feature fills one half of the route's target. `side` is the half the
/// next frame fills.
struct PrefixWriter {
    side: Arc<AtomicU32>,
}

impl GameFeatureFactory for PrefixWriter {
    fn name(&self) -> &'static str {
        "prefix writer"
    }

    fn targets(&self) -> Vec<TargetDeclaration> {
        [TARGET, LIT]
            .map(|name| TargetDeclaration::new(name, FORMAT, TargetExtent::Frame))
            .to_vec()
    }

    fn build(&self, context: &GameBuild<'_>) -> Result<Box<dyn FrameFeature>, FrameError> {
        Ok(Box::new(self.writer(context, false)))
    }

    fn build_depth_prefix(
        &self,
        context: &GameBuild<'_>,
    ) -> Result<Option<Box<dyn FrameFeature>>, FrameError> {
        Ok(Some(Box::new(self.writer(context, true))))
    }
}

impl PrefixWriter {
    fn writer(&self, context: &GameBuild<'_>, prefix: bool) -> Writer {
        Writer {
            targets: context.targets.clone(),
            pipeline: pipeline(context.context.device()),
            side: self.side.clone(),
            prefix,
        }
    }
}

fn pipeline(device: &wgpu::Device) -> wgpu::RenderPipeline {
    let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: Some("prefix writer"),
        source: wgpu::ShaderSource::Wgsl(HALF_WGSL.into()),
    });
    device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: Some("prefix writer"),
        layout: None,
        vertex: wgpu::VertexState {
            module: &module,
            entry_point: Some("vs"),
            compilation_options: wgpu::PipelineCompilationOptions::default(),
            buffers: &[],
        },
        fragment: Some(wgpu::FragmentState {
            module: &module,
            entry_point: Some("fs"),
            compilation_options: wgpu::PipelineCompilationOptions::default(),
            targets: &[Some(FORMAT.into())],
        }),
        primitive: wgpu::PrimitiveState::default(),
        depth_stencil: None,
        multisample: wgpu::MultisampleState::default(),
        multiview_mask: None,
        cache: None,
    })
}

/// The prefix feature, or the game's ordinary feature, which reads the target before Opaque.
#[derive(Clone)]
struct Writer {
    targets: GameTargets,
    pipeline: wgpu::RenderPipeline,
    side: Arc<AtomicU32>,
    prefix: bool,
}

impl Writer {
    /// In the prefix: the pass that fills a half, a second writer that also writes the depth, and
    /// a pass that reads the target into the prepass normals. Only the first one draws.
    fn specs(&self) -> Vec<GamePassSpec> {
        let target = ResourceRef::new(TARGET);
        let after_prepass =
            |occurrence| GamePassSpec::new(GamePlace::AfterDepthPrepass, occurrence);
        if !self.prefix {
            return vec![
                GamePassSpec::new(GamePlace::BeforeOpaque, 0)
                    .writing([ColorOutput::Target(ResourceRef::new(LIT))])
                    .reading([target]),
            ];
        }
        vec![
            after_prepass(0).writing([ColorOutput::Target(target)]),
            after_prepass(1)
                .writing([ColorOutput::Target(target)])
                .with_depth(DepthAccess::ReadWrite),
            after_prepass(2)
                .writing([ColorOutput::Prepass(FrameProduct::normals().resource())])
                .reading([target]),
        ]
    }
}

impl FrameFeature for Writer {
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
        if self.prefix && !prepass {
            return Ok(declaration);
        }
        for spec in self.specs() {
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

impl PreparedFeature for Writer {
    fn prepare(&mut self, _: &mut PrepareContext<'_>) -> Result<(), FrameError> {
        Ok(())
    }

    fn draw(&self, context: &DrawContext, pass: &mut wgpu::RenderPass<'_>) -> DrawRecord {
        if self.prefix && context.entry.occurrence() == 0 {
            let side = self.side.load(Ordering::SeqCst);
            pass.set_pipeline(&self.pipeline);
            pass.draw(0..6, side..side + 1);
        }
        DrawRecord::none()
    }
}

/// A cold depth-fitted scene whose route is registered before the game installs.
struct Fixture {
    context: GpuContext,
    scene: ShadowedScene,
    scheduler: FrameRenderer,
    side: Arc<AtomicU32>,
}

impl Fixture {
    fn new(writes: bool) -> Self {
        let context = context();
        let mut scene = shadowed(&context, &declared_scene(), settings()).unwrap();
        let gpu = scene.scene_mut();
        gpu.set_game_material_programs(&programs(0)).unwrap();
        gpu.set_deferred_route(Some(lit_route()));
        let mut scheduler = FrameRenderer::new(context.device());
        gpu.register_deferred_route(&mut scheduler);
        let side = Arc::new(AtomicU32::new(0));
        if writes {
            GamePasses::new()
                .with(Arc::new(PrefixWriter { side: side.clone() }))
                .install(&mut scheduler, &context, None)
                .unwrap();
        }
        scene
            .set_depth_fitting(
                &context,
                Some(SdsmSettings {
                    policy: AdoptionPolicy::Interactive {
                        latency_frames: 1,
                        contraction_frames: 0,
                    },
                    range: super::sdsm::policy(),
                }),
            )
            .unwrap();
        Self {
            context,
            scene,
            scheduler,
            side,
        }
    }

    /// Draws one frame and reads back the route's target.
    fn frame(&mut self, view: &SceneView, capture: bool) -> (Vec<[u8; 4]>, usize) {
        let target = OffscreenTarget::new(self.context.device(), view.viewport()).unwrap();
        self.scheduler
            .encoding()
            .render_depth_fitted(
                &self.context,
                view,
                ColorDepth {
                    color: &target.color_attachment(),
                    depth: &target.depth_attachment(),
                },
                HostFrame {
                    source_frame: None,
                    same_frame_capture: capture,
                    terms: &[],
                },
                &mut self.scene,
            )
            .unwrap();
        let texture = self.scene.scene_mut().route_texture(TARGET).unwrap();
        let width = texture.width();
        assert_eq!(
            [width, texture.height()],
            [view.viewport().width, view.viewport().height]
        );
        (read_rgba8(&self.context, &texture), width as usize)
    }
}

/// The meshes' texels hold the game's albedo, the written half holds the prefix's colour, and the
/// other half is clear, so nothing of an earlier frame shows.
fn assert_half((texels, width): (Vec<[u8; 4]>, usize), written: Option<u32>, frame: &str) {
    let mut drawn = 0;
    for (index, &texel) in texels.iter().enumerate() {
        let x = index % width;
        if texel == ALBEDO {
            drawn += 1;
        } else if x != width / 2 {
            let expected = if written == Some(u32::from(x > width / 2)) {
                WRITTEN
            } else {
                EMPTY
            };
            assert_eq!(
                texel,
                expected,
                "{frame}: column {x}, row {}",
                index / width
            );
        }
    }
    assert!(
        drawn > 16,
        "{frame}: the declared quad covers {drawn} texels"
    );
}

fn resized() -> SceneView {
    SceneView::new(
        crate::CameraPose {
            eye_millimeters: [0, -4_000, 6_500],
            target_millimeters: [0, 0, 0],
        },
        *effects(600_000).camera(),
        crate::Viewport {
            width: 129,
            height: 121,
        },
    )
    .unwrap()
}

fn prefix_writes_survive_the_route(capture: bool) {
    let _session = crate::test_support::SceneTestSession::acquire();
    let mut fixture = Fixture::new(true);
    assert_half(fixture.frame(&view(), capture), Some(0), "first frame");
    fixture.side.store(1, Ordering::SeqCst);
    assert_half(fixture.frame(&view(), capture), Some(1), "second frame");
    assert_half(fixture.frame(&resized(), capture), Some(1), "resized frame");
}

#[test]
fn shadowed_route_game_target_prefix_interactive() {
    prefix_writes_survive_the_route(false);
}

#[test]
fn shadowed_route_game_target_prefix_capture() {
    prefix_writes_survive_the_route(true);
}

#[test]
fn shadowed_route_without_a_prefix_writer_clears_its_target() {
    let _session = crate::test_support::SceneTestSession::acquire();
    for capture in [false, true] {
        let mut fixture = Fixture::new(false);
        for frame in ["first frame", "second frame"] {
            assert_half(fixture.frame(&view(), capture), None, frame);
        }
    }
}

/// Encodes the stock prefix, then the rest of the frame, as a caller without depth fitting does.
fn stock_prefix_frame(
    context: &GpuContext,
    scheduler: &mut FrameRenderer,
    gpu: &mut crate::draw::SceneGpu,
    pipelines: &crate::renderer::ScenePipelines,
    frame: &crate::frame::FrameUniform,
) {
    let device = context.device();
    let targets = scheduler.targets();
    let color =
        AttachmentView::new(ResourceRef::new("scene color"), targets.scene().texture()).unwrap();
    let depth =
        AttachmentView::new(ResourceRef::new("scene depth"), targets.depth().texture()).unwrap();
    let mut encoder = context.submission().begin(device).unwrap();
    let prefix = scheduler
        .stock_depth_prefix(device, PrefixScene { gpu, pipelines })
        .unwrap();
    let contribution = PrefixContribution {
        plan: &FramePlan {
            entries: FrameEntries::Declared(&[]),
            views: &[],
            requested: &[],
        },
        features: &mut [],
    };
    let scene = PrefixScene { gpu, pipelines };
    prefix
        .encode(scheduler, device, &mut encoder, scene, *frame, contribution)
        .unwrap();
    let attachments = ColorDepth {
        color: &color,
        depth: &depth,
    };
    let scene = PrefixScene { gpu, pipelines };
    scheduler
        .encoding()
        .encode_scene(device, &mut encoder, scene, attachments, *frame)
        .unwrap();
    encoder.finish().submit().unwrap().index().unwrap();
}

#[test]
fn stock_prefix_writes_survive_the_route() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = context();
    let source = super::shadowed_capture::with_prepass(&declared_scene());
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
    gpu.set_game_material_programs(&programs(0)).unwrap();
    gpu.set_deferred_route(Some(lit_route()));
    let mut scheduler = super::shadowed_capture::frame(&context, &source, &view());
    gpu.register_deferred_route(&mut scheduler);
    let side = Arc::new(AtomicU32::new(0));
    GamePasses::new()
        .with(Arc::new(PrefixWriter { side: side.clone() }))
        .install(&mut scheduler, &context, None)
        .unwrap();
    let frame = crate::frame::FrameUniform::new(&view(), source.effects()).unwrap();
    for written in [0, 1] {
        side.store(written, Ordering::SeqCst);
        stock_prefix_frame(&context, &mut scheduler, &mut gpu, &pipelines, &frame);
        let texture = gpu.route_texture(TARGET).unwrap();
        let texels = read_rgba8(&context, &texture);
        assert_half(
            (texels, texture.width() as usize),
            Some(written),
            "stock prefix frame",
        );
    }
}
