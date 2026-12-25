//! The engine G-buffer pass of a deferred route draws the game-declared meshes with the game's
//! G-buffer entry into the route's targets, and a scene without a route plans no such pass.
use super::declared_casters::{declared_scene, declared_scene_with_scale, programs};
use super::deferred_lighting::lit_route;
use super::fixture::{settings, view};
use super::*;
use crate::draw::DeferredRoute;
use crate::shadows::sdsm::{AdoptionPolicy, HostFrame, SdsmSettings};

/// A deferred-route scene in the offscreen colour format, as the depth-fitted
/// history tests draw it: the fitted host installs its own depth prefix.
fn lit_scene(context: &GpuContext) -> ShadowedScene {
    let mut renderer = shadowed(context, &declared_scene(), settings()).unwrap();
    renderer
        .scene_mut()
        .set_game_material_programs(&programs(0))
        .unwrap();
    renderer.scene_mut().set_deferred_route(Some(lit_route()));
    renderer
}

fn lit_scheduler(context: &GpuContext) -> crate::compositor::FrameRenderer {
    crate::compositor::FrameRenderer::new(context.device())
}

struct LitAttachments {
    color: worldrunner_render_post::AttachmentView,
    depth: worldrunner_render_post::AttachmentView,
}

fn lit_attachments(target: &OffscreenTarget) -> LitAttachments {
    LitAttachments {
        color: target.color_attachment(),
        depth: target.depth_attachment(),
    }
}

fn lit_depth_fitted(
    context: &GpuContext,
    scene_view: &SceneView,
    attachments: &LitAttachments,
    capture: bool,
) -> crate::shadows::sdsm::FittedFrame {
    let mut renderer = lit_scene(context);
    renderer
        .set_depth_fitting(
            context,
            Some(SdsmSettings {
                policy: AdoptionPolicy::Interactive {
                    latency_frames: 1,
                    contraction_frames: 0,
                },
                range: super::sdsm::policy(),
            }),
        )
        .unwrap();
    let mut scheduler = lit_scheduler(context);
    scheduler
        .encoding()
        .render_depth_fitted(
            context,
            scene_view,
            crate::compositor::ColorDepth {
                color: &attachments.color,
                depth: &attachments.depth,
            },
            HostFrame {
                source_frame: Some(0),
                same_frame_capture: capture,
                terms: &[],
            },
            &mut renderer,
        )
        .unwrap()
}

#[test]
fn deferred_route_lights_the_first_depth_fitted_frame() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = context();
    let scene_view = view();
    let mut target = OffscreenTarget::new(context.device(), scene_view.viewport()).unwrap();
    let attachments = lit_attachments(&target);
    let mut scheduler = lit_scheduler(&context);
    let mut baseline_scene = lit_scene(&context);
    let prepared = context
        .submission()
        .prepare(context.device(), |encoder, _| {
            scheduler.encoding().encode_shadowed(
                &context,
                &scene_view,
                crate::compositor::ColorDepth {
                    color: &attachments.color,
                    depth: &attachments.depth,
                },
                encoder,
                &mut baseline_scene,
            )
        })
        .unwrap();
    prepared.submit().unwrap().index().unwrap();
    let baseline = target.read_rgba8(&context).unwrap();
    for capture in [false, true] {
        lit_depth_fitted(&context, &scene_view, &attachments, capture);
        let image = target.read_rgba8(&context).unwrap();
        let lit = image
            .pixels
            .chunks_exact(4)
            .filter(|texel| texel != &[0, 0, 0, 0])
            .count();
        assert!(
            lit > 16,
            "depth-fitted first frame draws {lit} non-black texels (capture: {capture})"
        );
        if !capture {
            // The interactive first frame has no adopted fit, so it draws the
            // declared cascades exactly like the unfitted frame.
            assert_eq!(image.pixels, baseline.pixels);
        }
    }
}
/// The 0.25, 0.6, 0.75 albedo the test program's G-buffer entry writes, in `Rgba8Unorm`.
pub(super) const ALBEDO: [u8; 4] = [64, 153, 191, 255];

pub(super) fn read_rgba8(context: &GpuContext, texture: &wgpu::Texture) -> Vec<[u8; 4]> {
    let [width, height] = [texture.width(), texture.height()];
    let row = (width * 4).next_multiple_of(wgpu::COPY_BYTES_PER_ROW_ALIGNMENT);
    let buffer = context.device().create_buffer(&wgpu::BufferDescriptor {
        label: Some("G-buffer readback"),
        size: u64::from(row * height),
        usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    });
    let mut encoder = context.submission().begin(context.device()).unwrap();
    encoder.copy_texture_to_buffer(
        texture.as_image_copy(),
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
    // The lane submits on its own thread; the buffer is mapped only once the copy is submitted.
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
            let start = (y * row) as usize;
            bytes[start..start + (width * 4) as usize]
                .chunks_exact(4)
                .map(|texel| [texel[0], texel[1], texel[2], texel[3]])
                .collect::<Vec<_>>()
        })
        .collect()
}

pub(super) fn route() -> DeferredRoute {
    DeferredRoute::new(vec![("albedo", wgpu::TextureFormat::Rgba8Unorm)])
}

#[test]
fn shadowed_route_game_target_uses_one_texture() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = context();
    let mut renderer = shadowed(&context, &declared_scene(), settings()).unwrap();
    renderer.scene_mut().set_deferred_route(Some(route()));
    let mut scheduler = lit_scheduler(&context);
    renderer.scene_mut().register_deferred_route(&mut scheduler);
    crate::compositor::GamePasses::new()
        .with(super::sdsm::route_writer())
        .install(&mut scheduler, &context, None)
        .unwrap();
    let target = OffscreenTarget::new(context.device(), view().viewport()).unwrap();
    render_target(&mut renderer, &mut scheduler, &context, &view(), &target).unwrap();
    let game = scheduler.game_targets().texture("albedo").unwrap();
    let route = renderer.scene_mut().route_texture("albedo").unwrap();
    assert!(scheduler.game_targets().is_route_target("albedo"));
    assert_eq!(game, route);
}

fn frame(renderer: &mut ShadowedScene, context: &GpuContext) {
    let target = OffscreenTarget::new(context.device(), view().viewport()).unwrap();
    let mut scheduler = crate::compositor::FrameRenderer::new(context.device());
    render_target(renderer, &mut scheduler, context, &view(), &target).unwrap();
}

#[test]
fn retain_declared_route_from_keeps_texture_identity() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = context();
    let scene = declared_scene();
    let pipelines = crate::renderer::ScenePipelines::new(
        context.device(),
        crate::renderer::ScenePipelineOptions::new(OffscreenTarget::SCENE_FORMAT, 1),
    )
    .unwrap();
    let mut previous = crate::draw::SceneGpu::upload(
        context.device(),
        context.submission(),
        crate::draw::PreparedScene::new(&scene).unwrap(),
        &pipelines,
        None,
    )
    .unwrap();
    previous.set_game_material_programs(&programs(0)).unwrap();
    previous.set_deferred_route(Some(route()));
    let mut passes = Vec::new();
    let mut views = Vec::new();
    let mut declaration = worldrunner_render_post::FeatureDeclaration {
        passes: Vec::new(),
        effects: Vec::new(),
    };
    previous
        .plan_gbuffer(
            context.device(),
            [8, 8],
            &mut passes,
            &mut views,
            &mut declaration,
        )
        .unwrap();
    let before = previous.route_texture("albedo").unwrap();
    let mut next = crate::draw::SceneGpu::upload(
        context.device(),
        context.submission(),
        crate::draw::PreparedScene::new(&scene).unwrap(),
        &pipelines,
        None,
    )
    .unwrap();
    next.retain_declared_route_from(&previous).unwrap();
    let mut passes = Vec::new();
    let mut views = Vec::new();
    let mut declaration = worldrunner_render_post::FeatureDeclaration {
        passes: Vec::new(),
        effects: Vec::new(),
    };
    next.plan_gbuffer(
        context.device(),
        [8, 8],
        &mut passes,
        &mut views,
        &mut declaration,
    )
    .unwrap();
    let after = next.route_texture("albedo").unwrap();
    assert_eq!(before, after, "a retained route keeps its planned texture");
    assert_eq!(
        next.route_handle()
            .unwrap()
            .view("albedo")
            .unwrap()
            .texture(),
        &before,
        "a handle over the retained slot sees the same texture"
    );
}

#[test]
fn declared_meshes_draw_into_the_engine_gbuffer_with_the_game_entry() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = context();
    let mut renderer = shadowed(&context, &declared_scene(), settings()).unwrap();
    let gpu = renderer.scene_mut();
    gpu.set_game_material_programs(&programs(0)).unwrap();
    gpu.set_deferred_route(Some(route()));
    frame(&mut renderer, &context);
    let albedo = renderer
        .scene_mut()
        .gbuffer_texture(0)
        .expect("the route's albedo target");
    assert_eq!(
        [albedo.width(), albedo.height()],
        [view().viewport().width, view().viewport().height]
    );
    let texels = read_rgba8(&context, &albedo);
    let drawn = texels.iter().filter(|&&texel| texel == ALBEDO).count();
    assert!(drawn > 16, "the declared quad covers {drawn} texels");
    // The engine-format ground plane draws nothing into the G-buffer.
    assert_eq!(texels[0], [0; 4]);
    assert_eq!(
        drawn + texels.iter().filter(|&&t| t == [0; 4]).count(),
        texels.len()
    );
}

#[test]
fn gbuffer_unpack_restores_the_stored_position_scale() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = context();
    let capture = |scene| {
        let mut renderer = shadowed(&context, &scene, settings()).unwrap();
        renderer
            .scene_mut()
            .set_game_material_programs(&programs(0))
            .unwrap();
        renderer.scene_mut().set_deferred_route(Some(route()));
        frame(&mut renderer, &context);
        let albedo = renderer.scene_mut().gbuffer_texture(0).unwrap();
        read_rgba8(&context, &albedo)
    };
    let plain = capture(declared_scene());
    let packed = capture(declared_scene_with_scale(4.0));
    assert_eq!(packed, plain, "unpack restores the same G-buffer texels");
}

#[test]
fn a_scene_without_a_route_has_no_gbuffer() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = context();
    let mut renderer = shadowed(&context, &declared_scene(), settings()).unwrap();
    renderer
        .scene_mut()
        .set_game_material_programs(&programs(0))
        .unwrap();
    frame(&mut renderer, &context);
    assert!(renderer.scene_mut().gbuffer_texture(0).is_none());
}

/// The G-buffer entry reads the placement's own game record: the declared quad is object 1, so
/// changing record 1 changes its texels, and changing record 0 (the ground's) does not.
#[test]
fn a_declared_placement_reads_its_own_game_record() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = context();
    let capture = |records: [[f32; 4]; 3]| {
        let mut program = super::declared_casters::game_program(0);
        program.instance_data = records
            .into_iter()
            .flatten()
            .flat_map(f32::to_le_bytes)
            .collect::<Vec<_>>()
            .into();
        let mut programs = crate::object::GameMaterialPrograms::default();
        programs.register(program);
        let mut renderer = shadowed(&context, &declared_scene(), settings()).unwrap();
        renderer
            .scene_mut()
            .set_game_material_programs(&programs)
            .unwrap();
        renderer.scene_mut().set_deferred_route(Some(route()));
        frame(&mut renderer, &context);
        let albedo = renderer.scene_mut().gbuffer_texture(0).unwrap();
        read_rgba8(&context, &albedo)
    };
    let quad = [1.0, 0.0, 0.0, 1.0];
    let red = capture([[0.0; 4], quad, [0.0; 4]]);
    assert!(red.iter().filter(|&&t| t == [255, 0, 0, 255]).count() > 16);
    let ground_changed = capture([[0.0, 1.0, 0.0, 1.0], quad, [0.0; 4]]);
    assert_eq!(ground_changed, red, "record 0 belongs to the ground");
}

#[test]
fn deferred_gbuffer_targets_refuse_when_the_census_has_no_room() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = context();
    let mut renderer = shadowed(&context, &declared_scene(), settings()).unwrap();
    renderer
        .scene_mut()
        .set_game_material_programs(&programs(0))
        .unwrap();
    renderer.scene_mut().set_deferred_route(Some(route()));
    let census = context.submission().census().clone();
    let resident_targets = census
        .snapshot()
        .get(worldrunner_render_gpu::census::ResourceClass::RenderTarget);
    let held = u64::try_from(census.snapshot().total()).unwrap();
    let viewport = view().viewport();
    let albedo_bytes = u64::from(viewport.width) * u64::from(viewport.height) * 4;
    census.set_capacity(held + albedo_bytes + 1);

    let target = OffscreenTarget::new(context.device(), view().viewport()).unwrap();
    let mut scheduler = crate::compositor::FrameRenderer::new(context.device());
    let error = render_target(&mut renderer, &mut scheduler, &context, &view(), &target)
        .expect_err("the deferred targets exceed the remaining census capacity");

    let message = error.to_string();
    assert!(message.contains("deferred G-buffer depth"), "{message}");
    assert_eq!(
        census
            .snapshot()
            .get(worldrunner_render_gpu::census::ResourceClass::RenderTarget),
        resident_targets,
        "a refused route leaves no G-buffer target resident"
    );
}
