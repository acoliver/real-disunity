use super::super::deferred_depth_pixels::{Members, make_renderer, mixed_scene};
use super::super::deferred_gbuffer::{ALBEDO, read_rgba8};
use super::super::deferred_lighting::lit_route;
use super::super::shadowed_capture::{captured, frame};
use super::*;
use crate::compositor::{ColorDepth, plan_trace};
use crate::renderer::depth::DepthMode;

fn lit_frame(
    context: &GpuContext,
    independent: bool,
    members: Members,
) -> (ShadowedScene, crate::compositor::FrameRenderer, SceneView) {
    let scene = mixed_scene(members);
    let view = super::super::impostor::camera();
    let mut renderer = make_renderer(context, &scene);
    renderer
        .set_depth_fitting(context, None)
        .expect("disable fitting");
    renderer
        .scene_mut()
        .set_deferred_route(Some(lit_route().with_frame_depth()));
    let mut scheduler = frame(context, &scene, &view);
    if independent {
        scheduler.independent_depth_for_test(context.device());
    }
    (renderer, scheduler, view)
}

fn draw_lit(
    context: &GpuContext,
    renderer: &mut ShadowedScene,
    scheduler: &mut crate::compositor::FrameRenderer,
    view: &SceneView,
    label: &str,
) {
    let color = AttachmentView::new(
        ResourceRef::new("scene color"),
        scheduler.targets().scene().texture(),
    )
    .expect("scene color view");
    let depth = AttachmentView::new(
        ResourceRef::new("scene depth"),
        scheduler.targets().depth().texture(),
    )
    .expect("scene depth view");
    let _ = plan_trace::take();
    let result = super::super::render_views(
        renderer,
        scheduler,
        context,
        view,
        ColorDepth {
            color: &color,
            depth: &depth,
        },
    );
    assert!(
        result.is_ok(),
        "{label}: lit shared frame-depth draw must succeed: {result:?}"
    );
}

fn check_trace(expected_lighting_depth: &str) {
    let plans = plan_trace::take();
    let passes = plans
        .iter()
        .find(|plan| {
            plan.passes
                .iter()
                .any(|pass| pass.starts_with("DeferredLighting#0 "))
        })
        .expect("draw trace with DeferredLighting#0")
        .passes
        .iter()
        .collect::<Vec<_>>();
    let opaque = passes
        .iter()
        .find(|pass| pass.starts_with("Opaque#0 "))
        .expect("Opaque trace");
    let lighting = passes
        .iter()
        .find(|pass| pass.starts_with("DeferredLighting#0 "))
        .expect("lighting trace");
    assert!(
        opaque.contains("scene color:L") && opaque.contains("scene depth:L"),
        "Opaque must load colour and depth: {opaque}"
    );
    assert!(
        lighting.contains(expected_lighting_depth),
        "lighting depth trace mismatch: {lighting}"
    );
    if expected_lighting_depth == "scene depth:C" {
        assert!(
            !lighting.contains("scene depth:L!ro"),
            "independent lighting destination must be writable: {lighting}"
        );
    }
}

#[derive(Default)]
struct PixelCounts {
    route_only: usize,
    occluded: usize,
    lit_reference: usize,
    stock_control: usize,
    background_control: usize,
    visible_difference: usize,
}

fn assert_lighting_pixels(
    context: &GpuContext,
    scheduler: &crate::compositor::FrameRenderer,
    colour: &[u8],
) {
    let stock = capture_members(context, Members::STOCK);
    let alone = capture_members(context, Members::ALONE);
    let background = capture_members(context, Members::BACKGROUND);
    let actual_depth = read_depth(context, scheduler.targets().depth().texture());
    let stock_depth = read_depth(context, &stock.depth);
    let alone_depth = read_depth(context, &alone.depth);
    let images = PixelImages {
        colour,
        background: &background.colour,
        stock: &stock.colour,
        alone: &alone.colour,
        actual_depth: &actual_depth,
        stock_depth: &stock_depth,
        alone_depth: &alone_depth,
    };
    let mut counts = PixelCounts::default();
    for index in 0..actual_depth.len() {
        check_lighting_pixel(index, &images, &mut counts);
    }
    assert!(counts.route_only > 0, "route-only depth region is empty");
    assert!(counts.occluded > 0, "occluded depth region is empty");
    assert!(
        counts.lit_reference > 0,
        "lit ALONE HDR reference region is empty"
    );
    assert!(
        counts.stock_control > 0,
        "STOCK HDR control region is empty"
    );
    assert!(
        counts.background_control > 0,
        "BACKGROUND HDR control region is empty"
    );
    assert!(
        counts.visible_difference > 0,
        "lit and background HDR pixels must differ"
    );
}

struct PixelImages<'a> {
    colour: &'a [u8],
    background: &'a [u8],
    stock: &'a [u8],
    alone: &'a [u8],
    actual_depth: &'a [f32],
    stock_depth: &'a [f32],
    alone_depth: &'a [f32],
}

fn check_lighting_pixel(index: usize, images: &PixelImages<'_>, counts: &mut PixelCounts) {
    if images.stock_depth[index] >= 1.0 && images.alone_depth[index] < 1.0 {
        counts.route_only += 1;
        assert!(
            close(images.actual_depth[index], images.alone_depth[index]),
            "route-only depth mismatch at {index}"
        );
        assert_eq!(
            pixel(images.colour, index),
            pixel(images.alone, index),
            "ALONE HDR reference at {index}"
        );
        counts.lit_reference += 1;
    } else if images.stock_depth[index] < 1.0
        && images.alone_depth[index] > images.stock_depth[index]
    {
        counts.occluded += 1;
        assert!(
            close(images.actual_depth[index], images.stock_depth[index]),
            "occluded depth mismatch at {index}"
        );
        assert_eq!(
            pixel(images.colour, index),
            pixel(images.stock, index),
            "STOCK HDR control at {index}"
        );
        counts.stock_control += 1;
    } else if images.stock_depth[index] >= 1.0 && images.alone_depth[index] >= 1.0 {
        assert_eq!(
            pixel(images.colour, index),
            pixel(images.background, index),
            "BACKGROUND HDR control at {index}"
        );
        counts.background_control += 1;
    }
    if pixel(images.colour, index) != pixel(images.background, index) {
        counts.visible_difference += 1;
    }
}

struct ReferenceCapture {
    colour: Vec<u8>,
    depth: wgpu::Texture,
}

fn capture_members(context: &GpuContext, members: Members) -> ReferenceCapture {
    let (mut renderer, mut scheduler, view) = lit_frame(context, false, members);
    let colour = {
        draw_lit(context, &mut renderer, &mut scheduler, &view, "reference");
        captured(context, &scheduler).colour
    };
    let depth = scheduler.targets().depth().texture().clone();
    ReferenceCapture { colour, depth }
}

/// Reads the depth aspect, because the combined format cannot be copied as a whole.
fn read_depth(context: &GpuContext, texture: &wgpu::Texture) -> Vec<f32> {
    super::combined::read_aspect(context, texture, wgpu::TextureAspect::DepthOnly, 4)
        .chunks_exact(4)
        .map(|texel| f32::from_le_bytes(texel.try_into().expect("depth texel")))
        .collect()
}

fn pixel(bytes: &[u8], index: usize) -> [u8; 8] {
    bytes[index * 8..index * 8 + 8]
        .try_into()
        .expect("HDR pixel")
}

fn close(left: f32, right: f32) -> bool {
    (left - right).abs() <= 1.0e-6
}

#[test]
fn frame_depth_lighting_alias() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = GpuContext::shared_for_test_with_features(wgpu::Features::DEPTH32FLOAT_STENCIL8)
        .expect("combined-depth GPU");
    let (mut renderer, mut scheduler, view) = lit_frame(&context, false, Members::NO_CARD);
    let depth = AttachmentView::new(
        ResourceRef::new("scene depth"),
        scheduler.targets().depth().texture(),
    )
    .expect("depth view");
    assert_eq!(
        scheduler.forward_depth(renderer.scene_mut(), &depth),
        DepthMode::Reuse
    );
    let metadata = &scheduler.ssao.as_ref().expect("metadata depth").depth;
    assert_eq!(
        metadata,
        depth.texture(),
        "metadata and scene depth must be the same texture"
    );
    draw_lit(&context, &mut renderer, &mut scheduler, &view, "alias");
    check_trace("scene depth:L!ro");
    let capture = captured(&context, &scheduler);
    assert!(
        !capture.colour.is_empty(),
        "HDR lit image must contain pixels"
    );
    assert_lighting_pixels(&context, &scheduler, &capture.colour);
    let albedo = renderer
        .scene_mut()
        .gbuffer_texture(0)
        .expect("albedo target");
    assert!(
        read_rgba8(&context, &albedo).contains(&ALBEDO),
        "alias route has visible albedo"
    );
}

#[test]
fn frame_depth_lighting_copy() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = context();
    let (mut renderer, mut scheduler, view) = lit_frame(&context, true, Members::NO_CARD);
    let depth = AttachmentView::new(
        ResourceRef::new("scene depth"),
        scheduler.targets().depth().texture(),
    )
    .expect("depth view");
    let metadata = &scheduler.ssao.as_ref().expect("metadata depth").depth;
    assert_ne!(
        metadata,
        depth.texture(),
        "independent source and scene destination must differ"
    );
    let mode = scheduler.forward_depth(renderer.scene_mut(), &depth);
    assert_ne!(
        mode,
        DepthMode::Reuse,
        "independent destination must retain writable depth"
    );
    draw_lit(&context, &mut renderer, &mut scheduler, &view, "copy");
    // Lighting takes over the clear of Opaque, because the depth copy skips background pixels.
    check_trace("scene depth:C");
    let capture = captured(&context, &scheduler);
    assert!(
        !capture.colour.is_empty(),
        "HDR copy image must contain pixels"
    );
    assert_lighting_pixels(&context, &scheduler, &capture.colour);
}

#[test]
fn frame_depth_lighting_binding_probe() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = context();
    let scene = mixed_scene(Members::ALONE);
    let view = super::super::impostor::camera();
    let moved = view
        .with_raster_sample(view.viewport(), [0.35, 0.25])
        .expect("shift camera sample");
    let mut renderer = make_renderer(&context, &scene);
    renderer
        .set_depth_fitting(&context, None)
        .expect("disable fitting");
    renderer.scene_mut().set_deferred_route(Some(
        super::super::deferred_lighting_inputs::depth_probe_route().with_frame_depth(),
    ));
    let (first_albedo, _) = probe_draw(&context, &mut renderer, &scene, &view, "first");
    let (second_albedo, second_colour) =
        probe_draw(&context, &mut renderer, &scene, &moved, "second");
    let mut newly_covered = 0;
    for (index, pixel) in second_albedo.iter().enumerate() {
        if *pixel == ALBEDO && first_albedo[index] != ALBEDO {
            newly_covered += 1;
            assert_eq!(
                &second_colour[index * 8..index * 8 + 4],
                &[0, 0x3c, 0, 0],
                "newly covered pixel {index} must sample shared frame depth and be red"
            );
        }
    }
    assert!(
        newly_covered > 0,
        "camera change produced no newly covered albedo pixels"
    );
}

fn probe_draw(
    context: &GpuContext,
    renderer: &mut ShadowedScene,
    scene: &RenderScene,
    view: &SceneView,
    label: &str,
) -> (Vec<[u8; 4]>, Vec<u8>) {
    let mut scheduler = frame(context, scene, view);
    draw_lit(context, renderer, &mut scheduler, view, label);
    let albedo = renderer
        .scene_mut()
        .gbuffer_texture(0)
        .expect("probe albedo");
    (
        read_rgba8(context, &albedo),
        captured(context, &scheduler).colour,
    )
}

/// Uploads `source` with its programs and a lit route on frame depth.
fn unshadowed_scene(
    context: &GpuContext,
    source: &RenderScene,
) -> (crate::renderer::ScenePipelines, crate::draw::SceneGpu) {
    let pipelines = crate::renderer::ScenePipelines::new(
        context.device(),
        crate::renderer::ScenePipelineOptions {
            ssao: true,
            ..crate::renderer::ScenePipelineOptions::new(
                crate::offscreen::OffscreenTarget::SCENE_FORMAT,
                1,
            )
        },
    )
    .unwrap();
    let mut gpu = crate::test_support::upload_scene(
        context.device(),
        context.submission(),
        source,
        &pipelines,
    )
    .unwrap();
    gpu.set_game_material_programs(&super::super::declared_casters::programs(0))
        .unwrap();
    gpu.set_deferred_route(Some(lit_route().with_frame_depth()));
    (pipelines, gpu)
}

#[test]
fn frame_depth_lighting_unshadowed() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = context();
    let source = super::super::shadowed_capture::with_prepass(
        &super::super::declared_casters::declared_scene(),
    );
    let view = super::super::impostor::camera();
    let (pipelines, mut gpu) = unshadowed_scene(&context, &source);
    let mut scheduler = frame(&context, &source, &view);
    gpu.register_deferred_route(&mut scheduler);
    let color = AttachmentView::new(
        ResourceRef::new("scene color"),
        scheduler.targets().scene().texture(),
    )
    .unwrap();
    let depth = AttachmentView::new(
        ResourceRef::new("scene depth"),
        scheduler.targets().depth().texture(),
    )
    .unwrap();
    let mut encoder = context.submission().begin(context.device()).unwrap();
    let _ = plan_trace::take();
    let result = scheduler.encoding().encode_scene(
        context.device(),
        &mut encoder,
        crate::compositor::PrefixScene {
            gpu: &mut gpu,
            pipelines: &pipelines,
        },
        ColorDepth {
            color: &color,
            depth: &depth,
        },
        crate::frame::FrameUniform::new(&view, source.effects()).unwrap(),
    );
    assert!(
        result.is_ok(),
        "unshadowed lit frame-depth draw must succeed: {result:?}"
    );
    encoder.finish().submit().unwrap().index().unwrap();
    let trace = plan_trace::take();
    let lighting = trace
        .iter()
        .flat_map(|plan| &plan.passes)
        .find(|pass| pass.starts_with("DeferredLighting#0 "));
    assert!(
        lighting.is_some(),
        "unshadowed lighting trace must be submitted"
    );
    assert_unshadowed_pixels(&context, &gpu, &scheduler);
}

fn assert_unshadowed_pixels(
    context: &GpuContext,
    gpu: &crate::draw::SceneGpu,
    scheduler: &crate::compositor::FrameRenderer,
) {
    let colour =
        super::super::shadowed_capture::read(context, scheduler.targets().scene().texture());
    let depth = read_depth(
        context,
        &scheduler.ssao.as_ref().expect("prepass metadata").depth,
    );
    let albedo = gpu.gbuffer_texture(0).expect("unshadowed albedo");
    let albedo_pixels = read_rgba8(context, &albedo);
    let background = albedo_pixels
        .iter()
        .position(|pixel| *pixel != ALBEDO)
        .expect("unshadowed frame has a background pixel");
    let background_colour = &colour[background * 8..background * 8 + 8];
    let mut route_pixels = 0;
    for (index, pixel) in albedo_pixels.iter().enumerate() {
        if *pixel == ALBEDO {
            route_pixels += 1;
            assert!(depth[index] < 1.0, "unshadowed route depth at {index}");
            assert_ne!(
                &colour[index * 8..index * 8 + 8],
                background_colour,
                "unshadowed lit route pixel must differ from background at {index}"
            );
        }
    }
    assert!(route_pixels > 0, "unshadowed route has no lit pixels");
}

#[test]
fn frame_depth_opaque_on_independent_prepass() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = context();
    let scene = mixed_scene(Members::ALONE);
    let view = super::super::impostor::camera();
    let mut renderer = make_renderer(&context, &scene);
    renderer
        .set_depth_fitting(&context, None)
        .expect("disable fitting");
    renderer.scene_mut().set_deferred_route(Some(
        super::super::deferred_gbuffer::route().with_frame_depth(),
    ));
    let mut scheduler = frame(&context, &scene, &view);
    scheduler.independent_depth_for_test(context.device());
    let prepass_texture = scheduler
        .ssao
        .as_ref()
        .expect("prepass metadata")
        .depth
        .clone();
    let color = AttachmentView::new(
        ResourceRef::new("scene color"),
        scheduler.targets().scene().texture(),
    )
    .expect("scene color view");
    let depth = AttachmentView::new(ResourceRef::new("scene depth"), &prepass_texture)
        .expect("prepass depth view");
    let _ = plan_trace::take();
    let result = super::super::render_views(
        &mut renderer,
        &mut scheduler,
        &context,
        &view,
        ColorDepth {
            color: &color,
            depth: &depth,
        },
    );
    assert!(
        result.is_ok(),
        "unlit route on independent prepass must draw: {result:?}"
    );
    assert_independent_prepass_trace();
    assert_independent_prepass_pixels(&context, &mut renderer, &prepass_texture);
}

fn assert_independent_prepass_trace() {
    let plans = plan_trace::take();
    let passes = plans
        .iter()
        .flat_map(|plan| &plan.passes)
        .collect::<Vec<_>>();
    let opaque = passes
        .iter()
        .find(|pass| pass.starts_with("Opaque#0 "))
        .expect("Opaque trace");
    assert!(
        opaque.contains(" / prepass depth:L"),
        "Opaque must load prepass depth: {opaque}"
    );
    assert!(
        !opaque.contains("depth:C"),
        "Opaque must not clear prepass depth: {opaque}"
    );
}

fn assert_independent_prepass_pixels(
    context: &GpuContext,
    renderer: &mut ShadowedScene,
    prepass_texture: &wgpu::Texture,
) {
    let route = renderer
        .scene_mut()
        .gbuffer_texture(0)
        .expect("route albedo");
    let pixels = read_rgba8(context, &route);
    let depth_pixels = read_depth(context, prepass_texture);
    let mut route_only = 0;
    for (index, pixel) in pixels.iter().enumerate() {
        if *pixel == ALBEDO {
            route_only += 1;
            assert!(
                depth_pixels[index] < 1.0,
                "G-buffer lost prepass depth at route pixel {index}"
            );
        }
    }
    assert!(route_only > 0, "unlit route has no route-only pixels");
}
