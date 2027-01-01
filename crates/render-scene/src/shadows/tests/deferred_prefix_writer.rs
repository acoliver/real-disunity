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
    FrameFeature, FramePlan, FrameState, GameFeatureId, GamePassId, PassDeclaration, PlanningViews,
    PrepareContext, PreparedFeature,
};

mod cached_clear_colour;

const fn pass_id(feature: &'static str, pass: &'static str, index: u32) -> GamePassId {
    GamePassId {
        feature: GameFeatureId::new(feature),
        pass,
        index,
    }
}

const PREFIX_COLOUR: GamePassId = pass_id("prefix-writer", "prefix-colour", 0);
const TARGET_OUTPUT: GamePassId = pass_id("frame-colour", "target-output", 0);
const FRAME_OUTPUT: GamePassId = pass_id("frame-colour", "frame-output", 0);
const SECOND_FRAME_OUTPUT: GamePassId = pass_id("frame-colour", "frame-output", 1);
const TARGET: &str = "albedo";
/// The game's own target, which its pass before Opaque writes while it reads the route's.
const LIT: &str = "game lit";
const FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8Unorm;
const WRITTEN: [u8; 4] = [0, 255, 0, 255];
const EMPTY: [u8; 4] = [0; 4];
const FRAME_CLEAR: wgpu::Color = wgpu::Color {
    r: 0.1714,
    g: 0.2918,
    b: 0.4072,
    a: 1.0,
};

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

    fn targets(&self, _frame: &worldrunner_render_post::FrameConfig) -> Vec<TargetDeclaration> {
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
        let prefix_pass = |pass| GamePassSpec::new(pass_id("prefix-writer", pass, 0));
        if !self.prefix {
            return vec![
                GamePassSpec::new(pass_id("prefix-writer", "target-output", 0))
                    .at(FrameState::UnderOpaque)
                    .writing([ColorOutput::Target(ResourceRef::new(LIT))])
                    .reading([target]),
            ];
        }
        vec![
            GamePassSpec::new(PREFIX_COLOUR).writing([ColorOutput::Target(target)]),
            prefix_pass("prefix-depth")
                .writing([ColorOutput::Target(target)])
                .with_depth(DepthAccess::ReadWrite),
            prefix_pass("prefix-normals")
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
        if self.prefix && context.slot == PassSlot::Game(PREFIX_COLOUR) {
            let side = self.side.load(Ordering::SeqCst);
            pass.set_pipeline(&self.pipeline);
            pass.draw(0..6, side..side + 1);
        }
        DrawRecord::none()
    }
}

#[derive(Clone, Copy)]
enum FrameWriters {
    TargetThenFrame,
    Empty,
    Two,
}

struct FrameColorFactory {
    kind: FrameWriters,
}

impl GameFeatureFactory for FrameColorFactory {
    fn name(&self) -> &'static str {
        "frame colour writer"
    }

    fn targets(&self, _frame: &worldrunner_render_post::FrameConfig) -> Vec<TargetDeclaration> {
        vec![TargetDeclaration::new(LIT, FORMAT, TargetExtent::Frame)]
    }

    fn build(&self, context: &GameBuild<'_>) -> Result<Box<dyn FrameFeature>, FrameError> {
        let device = context.context.device();
        let pipelines = [
            frame_pipeline(device, FORMAT, [0, 255, 0]),
            frame_pipeline(
                device,
                crate::offscreen::OffscreenTarget::COLOR_FORMAT,
                [204, 51, 179],
            ),
            frame_pipeline(
                device,
                crate::offscreen::OffscreenTarget::COLOR_FORMAT,
                [51, 179, 77],
            ),
        ];
        Ok(Box::new(FrameColorFeature {
            targets: context.targets.clone(),
            kind: self.kind,
            pipelines,
        }))
    }
}

#[derive(Clone)]
struct FrameColorFeature {
    targets: GameTargets,
    kind: FrameWriters,
    pipelines: [wgpu::RenderPipeline; 3],
}

impl FrameFeature for FrameColorFeature {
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
        let specs = match self.kind {
            FrameWriters::TargetThenFrame | FrameWriters::Empty => vec![
                GamePassSpec::new(TARGET_OUTPUT)
                    .at(FrameState::UnderOpaque)
                    .writing([ColorOutput::Target(ResourceRef::new(LIT))]),
                GamePassSpec::new(FRAME_OUTPUT)
                    .at(FrameState::UnderOpaque)
                    .writing([ColorOutput::Frame]),
            ],
            FrameWriters::Two => vec![
                GamePassSpec::new(FRAME_OUTPUT)
                    .at(FrameState::UnderOpaque)
                    .writing([ColorOutput::Frame]),
                GamePassSpec::new(SECOND_FRAME_OUTPUT)
                    .at(FrameState::UnderOpaque)
                    .writing([ColorOutput::Frame]),
            ],
        };
        for spec in specs {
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

impl PreparedFeature for FrameColorFeature {
    fn prepare(&mut self, _: &mut PrepareContext<'_>) -> Result<(), FrameError> {
        Ok(())
    }

    fn draw(&self, context: &DrawContext, pass: &mut wgpu::RenderPass<'_>) -> DrawRecord {
        let index = match (self.kind, context.slot) {
            (
                FrameWriters::TargetThenFrame | FrameWriters::Empty,
                PassSlot::Game(TARGET_OUTPUT),
            ) => 0,
            (FrameWriters::TargetThenFrame, PassSlot::Game(FRAME_OUTPUT))
            | (FrameWriters::Two, PassSlot::Game(SECOND_FRAME_OUTPUT)) => 1,
            (FrameWriters::Two, PassSlot::Game(FRAME_OUTPUT)) => 2,
            _ => return DrawRecord::none(),
        };
        pass.set_pipeline(&self.pipelines[index]);
        if matches!(self.kind, FrameWriters::Two)
            && context.slot == PassSlot::Game(SECOND_FRAME_OUTPUT)
        {
            pass.set_scissor_rect(0, 0, 64, 120);
        }
        pass.draw(0..3, 0..1);
        DrawRecord::none()
    }
}

fn frame_pipeline(
    device: &wgpu::Device,
    format: wgpu::TextureFormat,
    rgb: [u8; 3],
) -> wgpu::RenderPipeline {
    let values = rgb.map(|value| f32::from(value) / 255.0);
    let shader = format!(
        r"@vertex fn vs(@builtin(vertex_index) i: u32) -> @builtin(position) vec4<f32> {{
 let p = array<vec2<f32>, 3>(vec2<f32>(-1.0,-1.0), vec2<f32>(3.0,-1.0), vec2<f32>(-1.0,3.0)); return vec4<f32>(p[i],0.5,1.0); }}
@fragment fn fs() -> @location(0) vec4<f32> {{ return vec4<f32>({},{},{},1.0); }}",
        values[0], values[1], values[2]
    );
    let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: Some("frame writer"),
        source: wgpu::ShaderSource::Wgsl(shader.into()),
    });
    device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: Some("frame writer"),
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
            targets: &[Some(format.into())],
        }),
        primitive: wgpu::PrimitiveState::default(),
        depth_stencil: None,
        multisample: wgpu::MultisampleState::default(),
        multiview_mask: None,
        cache: None,
    })
}
/// A cold depth-fitted scene whose route is registered before the game installs.
pub(super) struct Fixture {
    context: GpuContext,
    scene: ShadowedScene,
    scheduler: FrameRenderer,
    side: Arc<AtomicU32>,
}

impl Fixture {
    fn new(writes: bool) -> Self {
        Self::configured(writes, false)
    }

    pub(super) fn shared(writes: bool) -> Self {
        Self::configured(writes, true)
    }

    fn configured(writes: bool, shared: bool) -> Self {
        let context = context();
        let mut scene = shadowed(&context, &declared_scene(), settings()).unwrap();
        let gpu = scene.scene_mut();
        gpu.set_game_material_programs(&programs(0)).unwrap();
        let route = lit_route();
        gpu.set_deferred_route(Some(if shared {
            route.with_frame_depth()
        } else {
            route
        }));
        let mut scheduler = FrameRenderer::new(context.device());
        gpu.register_deferred_route(&mut scheduler);
        scheduler.set_clear_color(FRAME_CLEAR).unwrap();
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
    pub(super) fn frame(&mut self, view: &SceneView, capture: bool) -> (Vec<[u8; 4]>, usize) {
        self.frame_result(view, capture).unwrap()
    }

    pub(super) fn frame_result(
        &mut self,
        view: &SceneView,
        capture: bool,
    ) -> Result<(Vec<[u8; 4]>, usize), ShadowError> {
        let target = OffscreenTarget::new(self.context.device(), view.viewport()).unwrap();
        self.scheduler.encoding().render_depth_fitted(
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
        )?;
        let texture = self.scene.scene_mut().route_texture(TARGET).unwrap();
        let width = texture.width();
        assert_eq!(
            [width, texture.height()],
            [view.viewport().width, view.viewport().height]
        );
        Ok((read_rgba8(&self.context, &texture), width as usize))
    }
    fn output_frame(&mut self, view: &SceneView, capture: bool) -> Vec<[u8; 4]> {
        let mut target = OffscreenTarget::new(self.context.device(), view.viewport()).unwrap();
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
        let pixels = target.read_rgba8(&self.context).unwrap();
        pixels
            .pixels
            .chunks_exact(4)
            .map(|pixel| [pixel[0], pixel[1], pixel[2], pixel[3]])
            .collect()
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

pub(super) fn resized() -> SceneView {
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

fn frame_fixture(kind: FrameWriters) -> Fixture {
    let mut fixture = Fixture::new(false);
    GamePasses::new()
        .with(Arc::new(FrameColorFactory { kind }))
        .install(&mut fixture.scheduler, &fixture.context, None)
        .unwrap();
    fixture
}

fn srgb_byte(linear: f64) -> u8 {
    let encoded = if linear <= 0.003_130_8 {
        12.92 * linear
    } else {
        1.055 * linear.powf(1.0 / 2.4) - 0.055
    };
    let rounded = (encoded * 255.0).round();
    (u8::MIN..=u8::MAX)
        .find(|value| rounded < f64::from(*value) + 1.0)
        .unwrap_or(u8::MAX)
}

fn frame_rgb(rgb: [u8; 3]) -> [u8; 4] {
    [
        srgb_byte(f64::from(rgb[0]) / 255.0),
        srgb_byte(f64::from(rgb[1]) / 255.0),
        srgb_byte(f64::from(rgb[2]) / 255.0),
        255,
    ]
}

fn clear_pixel(color: wgpu::Color) -> [u8; 4] {
    [
        srgb_byte(color.r),
        srgb_byte(color.g),
        srgb_byte(color.b),
        srgb_byte(color.a),
    ]
}

fn assert_two_frame_colours(
    image: &[[u8; 4]],
    baseline: &[[u8; 4]],
    albedo: &[[u8; 4]],
    width: usize,
    capture: bool,
) {
    let clear = clear_pixel(FRAME_CLEAR);
    let first = frame_rgb([51, 179, 77]);
    let second = frame_rgb([204, 51, 179]);
    let mut left_count = 0;
    let mut right_count = 0;
    let mut baseline_count = 0;
    let mut albedo_count = 0;
    for (index, ((actual, base), material)) in image.iter().zip(baseline).zip(albedo).enumerate() {
        if *material == ALBEDO {
            assert_eq!(actual, base, "ALBEDO texel {index}");
            albedo_count += 1;
            continue;
        }
        if *base != clear {
            assert_eq!(actual, base, "baseline non-clear texel {index}");
            baseline_count += 1;
            continue;
        }
        let left = index % width < 64;
        let second_draws = left && index / width < 120;
        let expected = if second_draws { second } else { first };
        assert_eq!(actual, &expected, "uncovered game frame texel {index}");
        if left {
            left_count += 1;
        } else {
            right_count += 1;
        }
    }
    assert!(left_count > 0, "no left game-colour texels compared");
    assert!(right_count > 0, "no right game-colour texels compared");
    assert!(baseline_count > 0, "no baseline non-clear texels compared");
    assert!(albedo_count > 0, "no ALBEDO texels compared");
    eprintln!(
        "capture={capture}: game-left={left_count}, game-right={right_count}, baseline={baseline_count}, albedo={albedo_count}"
    );
}

#[test]
fn second_frame_writer_loads_the_first() {
    let _session = crate::test_support::SceneTestSession::acquire();
    for capture in [false, true] {
        let mut fixture = frame_fixture(FrameWriters::Two);
        let mut baseline_fixture = Fixture::new(false);
        let image = fixture.output_frame(&view(), capture);
        let (albedo, width) = fixture.frame(&view(), capture);
        let baseline = baseline_fixture.output_frame(&view(), capture);
        baseline_fixture.frame(&view(), capture);
        assert_two_frame_colours(&image, &baseline, &albedo, width, capture);
    }
}

#[test]
fn frame_colour_memo_replans_for_same_view_and_resize() {
    let _session = crate::test_support::SceneTestSession::acquire();
    for capture in [false, true] {
        let mut fixture = frame_fixture(FrameWriters::Two);
        let mut baseline = Fixture::new(false);
        for current_view in [&view(), &view(), &resized()] {
            let image = fixture.output_frame(current_view, capture);
            let (albedo, width) = fixture.frame(current_view, capture);
            let baseline_image = baseline.output_frame(current_view, capture);
            baseline.frame(current_view, capture);
            assert_two_frame_colours(&image, &baseline_image, &albedo, width, capture);
        }
    }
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
pub(super) fn stock_prefix_frame(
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
