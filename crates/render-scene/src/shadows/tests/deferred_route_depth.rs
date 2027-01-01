//! A game pass can attach the deferred route's depth and preserve G-buffer occlusion.
use super::declared_casters::{declared_scene, programs};
use super::deferred_gbuffer::{self, ALBEDO, read_rgba8};
use super::fixture::{settings, view};
use super::*;
use crate::compositor::{
    ColorOutput, DepthAccess, GameBuild, GameFeatureFactory, GamePassSpec, GamePasses, GameTargets,
    TargetDeclaration, TargetExtent,
};
use crate::{CameraPose, Viewport};
use std::sync::{
    Arc,
    atomic::{AtomicBool, AtomicU32, Ordering},
};
use worldrunner_render_post::{
    BuildContext, DrawContext, DrawRecord, FeatureDeclaration, FrameError, FrameFeature,
    FrameState, GameFeatureId, GamePassId, PassDeclaration, PlanningViews, PrepareContext,
    PreparedFeature, ResourceRef,
};

const DEPTH: &str = "route depth";
const GAME: [u8; 4] = [0, 255, 0, 255];
const GAME_WGSL: &str = "
@vertex fn vs(@builtin(vertex_index) i: u32) -> @builtin(position) vec4<f32> {
    let p = array<vec2<f32>, 6>(vec2(0.01, -0.7), vec2(0.7, -0.7), vec2(0.01, 0.7),
        vec2(0.01, 0.7), vec2(0.7, -0.7), vec2(0.7, 0.7));
    return vec4(p[i], depth_value, 1.0);
}
@fragment fn fs() -> @location(0) vec4<f32> { return vec4(0.0, 1.0, 0.0, 1.0); }
";

struct DepthGame {
    depth: Arc<AtomicU32>,
    draw: Arc<AtomicBool>,
    format: wgpu::TextureFormat,
    attach_named_depth: bool,
    depth_read_only: bool,
    declare_depth: bool,
    prefix: bool,
}

impl GameFeatureFactory for DepthGame {
    fn name(&self) -> &'static str {
        "deferred route depth test"
    }
    fn targets(&self, _frame: &worldrunner_render_post::FrameConfig) -> Vec<TargetDeclaration> {
        let mut targets = vec![TargetDeclaration::new(
            "albedo",
            wgpu::TextureFormat::Rgba8Unorm,
            TargetExtent::Frame,
        )];
        if self.declare_depth {
            targets.push(TargetDeclaration::new(
                DEPTH,
                self.format,
                TargetExtent::Frame,
            ));
        }
        targets
    }
    fn build(&self, context: &GameBuild<'_>) -> Result<Box<dyn FrameFeature>, FrameError> {
        let source = GAME_WGSL.replace(
            "depth_value",
            &f32::from_bits(self.depth.load(Ordering::SeqCst)).to_string(),
        );
        let module = context
            .context
            .device()
            .create_shader_module(wgpu::ShaderModuleDescriptor {
                label: Some("route depth test"),
                source: wgpu::ShaderSource::Wgsl(source.into()),
            });
        let pipeline =
            context
                .context
                .device()
                .create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                    label: Some("route depth test"),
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
                        targets: &[Some(wgpu::TextureFormat::Rgba8Unorm.into())],
                    }),
                    primitive: wgpu::PrimitiveState::default(),
                    depth_stencil: Some(wgpu::DepthStencilState {
                        format: wgpu::TextureFormat::Depth32Float,
                        depth_write_enabled: Some(!self.depth_read_only),
                        depth_compare: Some(wgpu::CompareFunction::Less),
                        stencil: wgpu::StencilState::default(),
                        bias: wgpu::DepthBiasState::default(),
                    }),
                    multisample: wgpu::MultisampleState::default(),
                    multiview_mask: None,
                    cache: None,
                });
        Ok(Box::new(DepthFeature {
            targets: context.targets.clone(),
            pipeline,
            draw: self.draw.clone(),
            attach_named_depth: self.attach_named_depth,
            depth_read_only: self.depth_read_only,
            prefix: self.prefix,
        }))
    }

    fn build_depth_prefix(
        &self,
        context: &GameBuild<'_>,
    ) -> Result<Option<Box<dyn FrameFeature>>, FrameError> {
        if self.prefix {
            Ok(Some(self.build(context)?))
        } else {
            Ok(None)
        }
    }
}

struct DepthFeature {
    targets: GameTargets,
    pipeline: wgpu::RenderPipeline,
    draw: Arc<AtomicBool>,
    attach_named_depth: bool,
    depth_read_only: bool,
    prefix: bool,
}

impl FrameFeature for DepthFeature {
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
        if self.prefix != self.targets.depth_prefix()
            || (self.prefix
                && !passes
                    .iter()
                    .any(|pass| pass.slot == worldrunner_render_post::PassSlot::DepthNormalPrepass))
        {
            return Ok(FeatureDeclaration {
                passes: Vec::new(),
                effects: Vec::new(),
            });
        }
        let id = |pass| GamePassId {
            feature: GameFeatureId::new("deferred-route-depth"),
            pass,
            index: 0,
        };
        let spec = if self.prefix {
            GamePassSpec::new(id("prefix-target-write"))
        } else {
            GamePassSpec::new(id("route-target-write")).at(FrameState::UnderOpaque)
        }
        .writing([ColorOutput::Target(ResourceRef::new("albedo"))]);
        let access = if self.depth_read_only {
            DepthAccess::ReadOnly
        } else {
            DepthAccess::ReadWrite
        };
        let spec = if self.attach_named_depth {
            spec.with_depth_target(ResourceRef::new(DEPTH), access)
        } else {
            spec.with_depth(access)
        };
        Ok(FeatureDeclaration {
            passes: vec![self.targets.plan_pass(&spec, passes, views)?],
            effects: Vec::new(),
        })
    }
    fn build(&self, _context: &BuildContext<'_>) -> Result<Box<dyn PreparedFeature>, FrameError> {
        Ok(Box::new(self.clone_feature()))
    }
}

impl DepthFeature {
    fn clone_feature(&self) -> Self {
        Self {
            targets: self.targets.clone(),
            pipeline: self.pipeline.clone(),
            draw: self.draw.clone(),
            attach_named_depth: self.attach_named_depth,
            depth_read_only: self.depth_read_only,
            prefix: self.prefix,
        }
    }
}

impl PreparedFeature for DepthFeature {
    fn prepare(&mut self, _context: &mut PrepareContext<'_>) -> Result<(), FrameError> {
        Ok(())
    }
    fn draw(&self, _context: &DrawContext, pass: &mut wgpu::RenderPass<'_>) -> DrawRecord {
        if self.draw.load(Ordering::SeqCst) {
            pass.set_pipeline(&self.pipeline);
            pass.draw(0..6, 0..1);
        }
        DrawRecord::none()
    }
}

fn game(
    depth: f32,
    enabled: bool,
    format: wgpu::TextureFormat,
    attach_named_depth: bool,
) -> (GamePasses, Arc<AtomicU32>, Arc<AtomicBool>) {
    game_with_access(depth, enabled, format, attach_named_depth, false)
}

fn game_with_access(
    depth: f32,
    enabled: bool,
    format: wgpu::TextureFormat,
    attach_named_depth: bool,
    depth_read_only: bool,
) -> (GamePasses, Arc<AtomicU32>, Arc<AtomicBool>) {
    let depth = Arc::new(AtomicU32::new(depth.to_bits()));
    let draw = Arc::new(AtomicBool::new(enabled));
    let factory = DepthGame {
        depth: depth.clone(),
        draw: draw.clone(),
        format,
        attach_named_depth,
        depth_read_only,
        declare_depth: true,
        prefix: false,
    };
    (GamePasses::new().with(Arc::new(factory)), depth, draw)
}

fn game_with_albedo_only() -> GamePasses {
    let factory = DepthGame {
        depth: Arc::new(AtomicU32::new(0.5_f32.to_bits())),
        draw: Arc::new(AtomicBool::new(false)),
        format: wgpu::TextureFormat::Depth32Float,
        attach_named_depth: false,
        depth_read_only: false,
        declare_depth: false,
        prefix: false,
    };
    GamePasses::new().with(Arc::new(factory))
}

pub(super) fn read_depth(context: &GpuContext, texture: &wgpu::Texture) -> Vec<f32> {
    let [width, height] = [texture.width(), texture.height()];
    let row = (width * 4).next_multiple_of(wgpu::COPY_BYTES_PER_ROW_ALIGNMENT);
    let buffer = context.device().create_buffer(&wgpu::BufferDescriptor {
        label: Some("route depth readback"),
        size: u64::from(row * height),
        usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    });
    let mut encoder = context.submission().begin(context.device()).unwrap();
    encoder.copy_texture_to_buffer(
        wgpu::TexelCopyTextureInfo {
            aspect: wgpu::TextureAspect::DepthOnly,
            ..texture.as_image_copy()
        },
        wgpu::TexelCopyBufferInfo {
            buffer: &buffer,
            layout: wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(row),
                rows_per_image: Some(height),
            },
        },
        texture.size(),
    );
    encoder.finish().submit().unwrap().index().unwrap();
    buffer
        .slice(..)
        .map_async(wgpu::MapMode::Read, |result| result.unwrap());
    context.submission().wait_submitted().unwrap();
    context
        .device()
        .poll(wgpu::PollType::wait_indefinitely())
        .unwrap();
    let bytes = buffer.slice(..).get_mapped_range().unwrap();
    (0..height)
        .flat_map(|y| {
            bytes[(y * row) as usize..(y * row + width * 4) as usize]
                .chunks_exact(4)
                .map(|b| f32::from_le_bytes(b.try_into().unwrap()))
                .collect::<Vec<_>>()
        })
        .collect()
}

fn render(
    context: &GpuContext,
    enabled: bool,
    depth: f32,
) -> (ShadowedScene, crate::compositor::FrameRenderer) {
    let mut renderer = shadowed(context, &declared_scene(), settings()).unwrap();
    renderer
        .scene_mut()
        .set_game_material_programs(&programs(0))
        .unwrap();
    renderer
        .scene_mut()
        .set_deferred_route(Some(deferred_gbuffer::route().with_depth_target(DEPTH)));
    let (passes, _, _) = game(depth, enabled, wgpu::TextureFormat::Depth32Float, true);
    let mut scheduler = crate::compositor::FrameRenderer::new(context.device());
    renderer.scene_mut().register_deferred_route(&mut scheduler);
    passes.install(&mut scheduler, context, None).unwrap();
    let target = OffscreenTarget::new(context.device(), view().viewport()).unwrap();
    render_target(&mut renderer, &mut scheduler, context, &view(), &target).unwrap();
    (renderer, scheduler)
}

fn game_coverage(width: u32, height: u32) -> Vec<bool> {
    let [width, height] = [width, height].map(|side| u16::try_from(side).unwrap());
    (0..height)
        .flat_map(|y| {
            (0..width).map(move |x| {
                let x = (f32::from(x) + 0.5) / f32::from(width);
                let y = (f32::from(y) + 0.5) / f32::from(height);
                (0.505..0.85).contains(&x) && (0.15..0.85).contains(&y)
            })
        })
        .collect()
}

fn assert_regions(image: &[[u8; 4]], game: &[bool], engine: &[bool], nearer: bool) {
    let mut regions = [0; 4];
    for (index, texel) in image.iter().enumerate() {
        let region = match (game[index], engine[index]) {
            (true, true) => {
                assert_eq!(*texel, if nearer { GAME } else { ALBEDO });
                0
            }
            (false, true) => {
                assert_eq!(*texel, ALBEDO);
                1
            }
            (true, false) => {
                assert_eq!(*texel, GAME);
                2
            }
            (false, false) => {
                assert_eq!(*texel, [0; 4]);
                3
            }
        };
        regions[region] += 1;
    }
    assert!(
        regions.into_iter().all(|count| count > 0),
        "regions: {regions:?}"
    );
}

#[test]
fn game_depth_tests_against_route_meshes_nearer_and_farther() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = context();
    let (_renderer, scheduler) = render(&context, false, 0.2);
    let depths = read_depth(&context, &scheduler.game_targets().texture(DEPTH).unwrap());
    let engine: Vec<bool> = depths.iter().map(|depth| *depth < 0.999).collect();
    let viewport = view().viewport();
    let game = game_coverage(viewport.width, viewport.height);
    let overlap_depths = depths
        .iter()
        .zip(&game)
        .filter_map(|(depth, covered)| (*covered && *depth < 0.999).then_some(*depth))
        .collect::<Vec<_>>();
    assert!(!overlap_depths.is_empty(), "engine and game meshes overlap");
    for nearer in [true, false] {
        let boundary = if nearer {
            overlap_depths.iter().copied().fold(1.0, f32::min)
        } else {
            overlap_depths.iter().copied().fold(0.0, f32::max)
        };
        let game_depth = if nearer {
            (boundary - 0.1).max(0.01)
        } else {
            f32::midpoint(boundary, 1.0)
        };
        let (_renderer, scheduler) = render(&context, true, game_depth);
        let image = read_rgba8(
            &context,
            &scheduler.game_targets().texture("albedo").unwrap(),
        );
        assert_regions(&image, &game, &engine, nearer);
    }
}
fn prefix_fixture(
    context: &GpuContext,
    source: &RenderScene,
    pipelines: &crate::renderer::ScenePipelines,
) -> (
    crate::draw::SceneGpu,
    crate::compositor::FrameRenderer,
    Arc<AtomicBool>,
) {
    let mut gpu = crate::test_support::upload_scene(
        context.device(),
        context.submission(),
        source,
        pipelines,
    )
    .unwrap();
    gpu.set_game_material_programs(&programs(0)).unwrap();
    gpu.set_deferred_route(Some(deferred_gbuffer::route().with_depth_target(DEPTH)));
    let mut scheduler = super::shadowed_capture::frame(context, source, &view());
    gpu.register_deferred_route(&mut scheduler);
    let draw = Arc::new(AtomicBool::new(false));
    let game = DepthGame {
        depth: Arc::new(AtomicU32::new(0.01_f32.to_bits())),
        draw: draw.clone(),
        format: wgpu::TextureFormat::Depth32Float,
        attach_named_depth: true,
        depth_read_only: false,
        declare_depth: true,
        prefix: true,
    };
    GamePasses::new()
        .with(Arc::new(game))
        .install(&mut scheduler, context, None)
        .unwrap();
    (gpu, scheduler, draw)
}

#[test]
fn prefix_writer_clears_named_depth_and_gbuffer_loads_its_write() {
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
    let frame = crate::frame::FrameUniform::new(&view(), source.effects()).unwrap();
    let (mut writer, mut scheduler, draw) = prefix_fixture(&context, &source, &pipelines);
    draw.store(true, Ordering::SeqCst);
    super::deferred_prefix_writer::stock_prefix_frame(
        &context,
        &mut scheduler,
        &mut writer,
        &pipelines,
        &frame,
    );
    let first = read_depth(&context, &writer.route_texture(DEPTH).unwrap());
    let coverage = game_coverage(view().viewport().width, view().viewport().height);
    assert!(
        coverage
            .iter()
            .zip(&first)
            .any(|(covered, depth)| { *covered && (*depth - 0.01).abs() < 0.0001 }),
        "the G-buffer pass loads the depth written by the game prefix"
    );

    draw.store(false, Ordering::SeqCst);
    super::deferred_prefix_writer::stock_prefix_frame(
        &context,
        &mut scheduler,
        &mut writer,
        &pipelines,
        &frame,
    );
    let second = read_depth(&context, &writer.route_texture(DEPTH).unwrap());
    let (mut fresh, mut fresh_scheduler, _) = prefix_fixture(&context, &source, &pipelines);
    super::deferred_prefix_writer::stock_prefix_frame(
        &context,
        &mut fresh_scheduler,
        &mut fresh,
        &pipelines,
        &frame,
    );
    let fresh_depth = read_depth(&context, &fresh.route_texture(DEPTH).unwrap());
    assert_eq!(
        second, fresh_depth,
        "a frame with no game draw starts cleared"
    );
}

#[test]
fn declared_depth_is_the_gbuffer_depth_route_target() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = context();
    let (mut renderer, scheduler) = render(&context, false, 0.5);
    assert!(scheduler.game_targets().is_route_target(DEPTH));
    let shared = scheduler.game_targets().texture(DEPTH).unwrap();
    let gbuffer_depth = renderer.scene_mut().gbuffer_textures().pop().unwrap();
    assert_eq!(shared, gbuffer_depth);
}

#[test]
fn route_depth_borrow_rejects_a_mismatched_target_format() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = context();
    let mut renderer = shadowed(&context, &declared_scene(), settings()).unwrap();
    renderer
        .scene_mut()
        .set_game_material_programs(&programs(0))
        .unwrap();
    renderer
        .scene_mut()
        .set_deferred_route(Some(deferred_gbuffer::route().with_depth_target(DEPTH)));
    let (passes, _, _) = game(0.5, false, wgpu::TextureFormat::Rgba8Unorm, true);
    let mut scheduler = crate::compositor::FrameRenderer::new(context.device());
    renderer.scene_mut().register_deferred_route(&mut scheduler);
    assert!(matches!(
        passes.install(&mut scheduler, &context, None),
        Err(worldrunner_render_post::PostError::Allocation(_))
    ));
}

fn render_without_named_depth(
    context: &GpuContext,
) -> (ShadowedScene, crate::compositor::FrameRenderer) {
    let mut renderer = shadowed(context, &declared_scene(), settings()).unwrap();
    renderer
        .scene_mut()
        .set_game_material_programs(&programs(0))
        .unwrap();
    renderer
        .scene_mut()
        .set_deferred_route(Some(deferred_gbuffer::route()));
    let (passes, _, _) = game(0.5, false, wgpu::TextureFormat::Rgba8Unorm, false);
    let mut scheduler = crate::compositor::FrameRenderer::new(context.device());
    renderer.scene_mut().register_deferred_route(&mut scheduler);
    passes.install(&mut scheduler, context, None).unwrap();
    let target = OffscreenTarget::new(context.device(), view().viewport()).unwrap();
    render_target(&mut renderer, &mut scheduler, context, &view(), &target).unwrap();
    (renderer, scheduler)
}

#[test]
fn route_without_named_depth_keeps_private_depth() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = context();
    let (mut renderer, scheduler) = render_without_named_depth(&context);
    assert!(!scheduler.game_targets().is_route_target(DEPTH));
    let private = scheduler.game_targets().texture(DEPTH).unwrap();
    let route_depth = renderer.scene_mut().gbuffer_textures().pop().unwrap();
    assert_ne!(private, route_depth);
}

#[test]
fn configured_game_borrows_named_route_depth_through_resize() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = context();
    let route = deferred_gbuffer::route().with_depth_target(DEPTH);
    let (_slot, handle) = route.shared_slot();
    let (passes, _, _) = game(0.5, false, wgpu::TextureFormat::Depth32Float, true);
    let mut settings = crate::compositor::RendererConfiguration::new(
        [32, 24],
        wgpu::TextureFormat::Rgba8UnormSrgb,
        worldrunner_render_post::ToneMap::Reinhard,
    );
    settings.game_passes = passes;
    let mut configured = crate::compositor::ConfiguredFrameRenderer::new_with_route(
        &context,
        settings.clone(),
        worldrunner_render_gpu::configuration::AllocationBudget(64 << 20),
        Some(handle),
        None,
    )
    .unwrap();
    settings.frame.size = [64, 48];
    assert!(configured.reconfigure(&context, settings).is_ok());
}

#[test]
fn named_depth_without_route_is_refused_as_non_colour() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = context();
    let (passes, _, _) = game(0.5, false, wgpu::TextureFormat::Depth32Float, true);
    let mut settings = crate::compositor::RendererConfiguration::new(
        [32, 24],
        wgpu::TextureFormat::Rgba8UnormSrgb,
        worldrunner_render_post::ToneMap::Reinhard,
    );
    settings.game_passes = passes;
    let result = crate::compositor::ConfiguredFrameRenderer::new(
        &context,
        settings,
        worldrunner_render_gpu::configuration::AllocationBudget(64 << 20),
    );
    assert!(matches!(
        result,
        Err(worldrunner_render_gpu::configuration::ConfigurationError::Allocation(
            worldrunner_render_post::PostError::Allocation(message)
        )) if message.contains("format is not a renderable colour format")
    ));
}

#[test]
#[should_panic(expected = "depth")]
fn route_depth_name_cannot_match_a_colour_name() {
    let _ = deferred_gbuffer::route().with_depth_target("albedo");
}

#[test]
fn configured_route_depth_is_replaced_after_resize() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = context();
    let (mut renderer, mut scheduler) = route_renderer(&context);
    let (first_game_depth, first_route_depth) =
        render_sized(&mut renderer, &mut scheduler, &context, [32, 24]);
    assert_eq!(first_game_depth, first_route_depth);

    let (resized_game_depth, resized_route_depth) =
        render_sized(&mut renderer, &mut scheduler, &context, [64, 48]);
    assert_eq!(resized_game_depth, resized_route_depth);
    assert_ne!(first_route_depth, resized_route_depth);
    assert_eq!(
        [resized_route_depth.width(), resized_route_depth.height()],
        [64, 48]
    );
}

fn route_renderer(context: &GpuContext) -> (ShadowedScene, crate::compositor::FrameRenderer) {
    let mut renderer = shadowed(context, &declared_scene(), settings()).unwrap();
    renderer
        .scene_mut()
        .set_game_material_programs(&programs(0))
        .unwrap();
    renderer
        .scene_mut()
        .set_deferred_route(Some(deferred_gbuffer::route().with_depth_target(DEPTH)));
    let (passes, _, _) = game(0.5, false, wgpu::TextureFormat::Depth32Float, true);
    let mut scheduler = crate::compositor::FrameRenderer::new(context.device());
    renderer.scene_mut().register_deferred_route(&mut scheduler);
    passes.install(&mut scheduler, context, None).unwrap();
    (renderer, scheduler)
}

fn render_sized(
    renderer: &mut ShadowedScene,
    scheduler: &mut crate::compositor::FrameRenderer,
    context: &GpuContext,
    size: [u32; 2],
) -> (wgpu::Texture, wgpu::Texture) {
    let scene_view = SceneView::new(
        CameraPose {
            eye_millimeters: [0, -4_000, 6_500],
            target_millimeters: [0, 0, 0],
        },
        *fixture::effects(600_000).camera(),
        Viewport {
            width: size[0],
            height: size[1],
        },
    )
    .unwrap();
    let target = OffscreenTarget::new(context.device(), scene_view.viewport()).unwrap();
    render_target(renderer, scheduler, context, &scene_view, &target).unwrap();
    let game_depth = scheduler.game_targets().texture(DEPTH).unwrap();
    let route_depth = renderer.scene_mut().gbuffer_textures().pop().unwrap();
    (game_depth, route_depth)
}

#[test]
fn read_only_named_route_depth_loads_and_rejects_game_depth_writes() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = context();
    let (_disabled_scene, disabled) = render_read_only(&context, false, 0.5);
    let (_enabled_scene, enabled) = render_read_only(&context, true, 0.01);
    let disabled_depth = read_depth(&context, &disabled.game_targets().texture(DEPTH).unwrap());
    let enabled_depth = read_depth(&context, &enabled.game_targets().texture(DEPTH).unwrap());
    assert_eq!(
        enabled_depth, disabled_depth,
        "read-only game pass preserves route depth"
    );
    let engine: Vec<bool> = disabled_depth.iter().map(|depth| *depth < 0.999).collect();
    let viewport = view().viewport();
    let game = game_coverage(viewport.width, viewport.height);
    let image = read_rgba8(&context, &enabled.game_targets().texture("albedo").unwrap());
    assert_regions(&image, &game, &engine, true);
}

fn render_read_only(
    context: &GpuContext,
    enabled: bool,
    depth: f32,
) -> (ShadowedScene, crate::compositor::FrameRenderer) {
    let mut renderer = shadowed(context, &declared_scene(), settings()).unwrap();
    renderer
        .scene_mut()
        .set_game_material_programs(&programs(0))
        .unwrap();
    renderer
        .scene_mut()
        .set_deferred_route(Some(deferred_gbuffer::route().with_depth_target(DEPTH)));
    let (passes, _, _) = game_with_access(
        depth,
        enabled,
        wgpu::TextureFormat::Depth32Float,
        true,
        true,
    );
    let mut scheduler = crate::compositor::FrameRenderer::new(context.device());
    renderer.scene_mut().register_deferred_route(&mut scheduler);
    passes.install(&mut scheduler, context, None).unwrap();
    let target = OffscreenTarget::new(context.device(), view().viewport()).unwrap();
    render_target(&mut renderer, &mut scheduler, context, &view(), &target).unwrap();
    (renderer, scheduler)
}

#[test]
fn configured_depth_borrow_does_not_increase_inventory_bytes() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = context();
    let route = deferred_gbuffer::route().with_depth_target(DEPTH);
    let (_slot, handle) = route.shared_slot();
    let base = configuration_bytes(&context, game_with_albedo_only(), Some(handle.clone()));
    let (passes, _, _) = game(0.5, false, wgpu::TextureFormat::Depth32Float, true);
    let borrowing = configuration_bytes(&context, passes, Some(handle));
    assert_eq!(base, borrowing);
}

fn configuration_bytes(
    context: &GpuContext,
    passes: GamePasses,
    route: Option<crate::compositor::RouteHandle>,
) -> u64 {
    let mut settings = crate::compositor::RendererConfiguration::new(
        [32, 24],
        wgpu::TextureFormat::Rgba8UnormSrgb,
        worldrunner_render_post::ToneMap::Reinhard,
    );
    settings.game_passes = passes;
    crate::compositor::ConfiguredFrameRenderer::new_with_route(
        context,
        settings,
        worldrunner_render_gpu::configuration::AllocationBudget(64 << 20),
        route,
        None,
    )
    .unwrap()
    .resident_bytes(&context.device().limits())
    .unwrap()
}
