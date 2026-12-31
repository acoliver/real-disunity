use super::super::deferred_depth_pixels::{Members, make_renderer, mixed_scene_at};
use super::super::deferred_gbuffer::{ALBEDO, read_rgba8, route};
use super::super::deferred_route_depth::read_depth;
use super::*;
use crate::compositor::{ColorDepth, FrameRenderer};
use worldrunner_render_post::{
    AttachmentDeclaration, AttachmentLoad, AttachmentView, FeatureDeclaration, PassDeclaration,
    PassSlot, ResourceRef,
};

/// A route answers for its private depth only by a name it was given.
const PRIVATE_DEPTH: &str = "private depth";

struct Pixels {
    albedo: Vec<[u8; 4]>,
    depth: Vec<f32>,
    linear: Vec<f32>,
}

fn read_linear(context: &GpuContext, frame: &FrameRenderer) -> Vec<f32> {
    let (linear, _) = frame.depth_statistics_source().unwrap().unwrap();
    super::super::shadowed_capture::read(context, linear.texture())
        .chunks_exact(4)
        .map(|bytes| f32::from_le_bytes(bytes.try_into().unwrap()))
        .collect()
}

fn render(context: &GpuContext, members: Members, position: [i64; 3], shared: bool) -> Pixels {
    let scene = mixed_scene_at(members, position);
    let view = super::super::impostor::camera();
    let mut renderer = make_renderer(context, &scene);
    renderer.set_depth_fitting(context, None).unwrap();
    let deferred = if shared {
        route().with_frame_depth()
    } else {
        route().with_depth_target(PRIVATE_DEPTH)
    };
    renderer.scene_mut().set_deferred_route(Some(deferred));
    let mut frame = FrameRenderer::hdr(
        context,
        [view.viewport().width, view.viewport().height],
        crate::offscreen::OffscreenTarget::COLOR_FORMAT,
        1,
        worldrunner_render_post::ToneMap::Reinhard,
        scene.effects(),
    )
    .unwrap();
    let color = AttachmentView::new(
        ResourceRef::new("scene color"),
        frame.targets().scene().texture(),
    )
    .unwrap();
    let depth = AttachmentView::new(
        ResourceRef::new("scene depth"),
        frame.targets().depth().texture(),
    )
    .unwrap();
    let result = super::super::render_views(
        &mut renderer,
        &mut frame,
        context,
        &view,
        ColorDepth {
            color: &color,
            depth: &depth,
        },
    );
    assert!(
        result.is_ok(),
        "frame-depth test draw must succeed: {result:?}"
    );
    read_pixels(context, &mut renderer, &frame, shared)
}

fn read_pixels(
    context: &GpuContext,
    renderer: &mut crate::shadows::ShadowedScene,
    frame: &FrameRenderer,
    shared: bool,
) -> Pixels {
    let albedo = renderer
        .scene_mut()
        .gbuffer_texture(0)
        .map_or_else(Vec::new, |texture| read_rgba8(context, &texture));
    let depth = if shared {
        frame.ssao.as_ref().unwrap().depth.clone()
    } else {
        renderer.scene_mut().route_texture(PRIVATE_DEPTH).unwrap()
    };
    let linear = read_linear(context, frame);
    Pixels {
        albedo,
        depth: read_depth(context, &depth),
        linear,
    }
}

const LINEAR_RELATIVE_TOLERANCE: f32 = 1.0e-4;
const DEVICE_DEPTH_TOLERANCE: f32 = 1.0e-6;

#[derive(Clone, Copy)]
enum DepthRegion {
    Behind,
    Front,
    RouteOnly,
}

impl DepthRegion {
    const ALL: [Self; 3] = [Self::Behind, Self::Front, Self::RouteOnly];

    fn label(self) -> &'static str {
        match self {
            Self::Behind => "behind",
            Self::Front => "front",
            Self::RouteOnly => "route-only",
        }
    }
}

#[derive(Default)]
struct RegionResult {
    pixels: usize,
    /// Pixels where the declared surface has another linear depth than the stock frame.
    linear_changes: usize,
    violations: usize,
    first_bad: Option<String>,
}

fn close_depth(actual: f32, expected: f32) -> bool {
    (actual - expected).abs() <= DEVICE_DEPTH_TOLERANCE
}

fn close_linear(actual: f32, expected: f32) -> bool {
    (actual - expected).abs() <= LINEAR_RELATIVE_TOLERANCE * expected.abs().max(1.0e-6)
}

fn classify(stock: f32, alone: f32) -> Option<DepthRegion> {
    if stock > 0.0 && stock < 1.0 && alone > 0.0 && alone < 1.0 {
        if stock + DEVICE_DEPTH_TOLERANCE < alone {
            return Some(DepthRegion::Behind);
        }
        if alone + DEVICE_DEPTH_TOLERANCE < stock {
            return Some(DepthRegion::Front);
        }
    }
    if stock >= 1.0 && alone > 0.0 && alone < 1.0 {
        return Some(DepthRegion::RouteOnly);
    }
    None
}

fn check_region_pixel(
    region: DepthRegion,
    index: usize,
    stock: &Pixels,
    alone: &Pixels,
    no_card: &Pixels,
) -> Option<String> {
    let (expected_depth, expected_linear, expected_albedo) = match region {
        DepthRegion::Behind => (stock.depth[index], stock.linear[index], [0; 4]),
        DepthRegion::Front | DepthRegion::RouteOnly => {
            (alone.depth[index], alone.linear[index], ALBEDO)
        }
    };
    let linear_matches = close_linear(no_card.linear[index], expected_linear);
    (no_card.albedo[index] != expected_albedo
        || !close_depth(no_card.depth[index], expected_depth)
        || !linear_matches)
        .then(|| {
            format!(
                "pixel={index} stock=({}, {}) alone=({}, {}) no_card=({:?}, {}, {})",
                stock.depth[index],
                stock.linear[index],
                alone.depth[index],
                alone.linear[index],
                no_card.albedo[index],
                no_card.depth[index],
                no_card.linear[index]
            )
        })
}

fn check_position(context: &GpuContext, position: [i64; 3], required: [DepthRegion; 2]) {
    let stock = render(context, Members::STOCK, position, true);
    let alone = render(context, Members::ALONE, position, true);
    let no_card = render(context, Members::NO_CARD, position, true);
    let mut results: [RegionResult; 3] = Default::default();
    let mut unclassified = 0;
    for index in 0..stock.depth.len() {
        let Some(region) = classify(stock.depth[index], alone.depth[index]) else {
            if stock.depth[index] < 1.0 || alone.depth[index] < 1.0 {
                unclassified += 1;
            }
            continue;
        };
        let result = &mut results[region as usize];
        result.pixels += 1;
        if !close_linear(alone.linear[index], stock.linear[index]) {
            result.linear_changes += 1;
        }
        if let Some(bad) = check_region_pixel(region, index, &stock, &alone, &no_card) {
            result.violations += 1;
            result.first_bad.get_or_insert(bad);
        }
    }
    for region in DepthRegion::ALL {
        let result = &results[region as usize];
        assert_eq!(
            result.violations,
            0,
            "{} position={position:?} first_bad={} unclassified={unclassified}",
            region.label(),
            result.first_bad.as_deref().unwrap_or("none")
        );
    }
    for region in required {
        let result = &results[region as usize];
        assert!(
            result.pixels > 0,
            "{} position={position:?} region is empty; unclassified={unclassified}",
            region.label()
        );
        assert!(
            result.linear_changes > 0,
            "{} position={position:?} has the same linear depth with and without the route",
            region.label()
        );
    }
}

fn foreground_interior(
    index: usize,
    width: usize,
    height: usize,
    first: &[f32],
    second: &[f32],
) -> bool {
    let x = index % width;
    let y = index / width;
    if x == 0 || x + 1 >= width || y == 0 || y + 1 >= height {
        return false;
    }
    [index - 1, index + 1, index - width, index + width]
        .into_iter()
        .all(|neighbor| first[neighbor] < 1.0 && second[neighbor] < 1.0)
}

fn assert_private_reference(context: &GpuContext) {
    let position = [-457, 0, 2000];
    let private_alone = render(context, Members::ALONE, position, false);
    let shared_alone = render(context, Members::ALONE, position, true);
    let private_no_card = render(context, Members::NO_CARD, position, false);
    let shared_stock = render(context, Members::STOCK, position, true);
    let viewport = super::super::impostor::camera().viewport();
    let width = usize::try_from(viewport.width).unwrap();
    let height = usize::try_from(viewport.height).unwrap();
    let mut interior = 0;
    let mut private_behind = 0;
    for index in 0..shared_alone.depth.len() {
        if shared_alone.depth[index] < 1.0
            && private_alone.depth[index] < 1.0
            && foreground_interior(
                index,
                width,
                height,
                &shared_alone.depth,
                &private_alone.depth,
            )
        {
            interior += 1;
            assert!(
                close_depth(private_alone.depth[index], shared_alone.depth[index]),
                "private/shared ALONE depth differs at interior pixel {index}: {} vs {}",
                private_alone.depth[index],
                shared_alone.depth[index]
            );
            assert_eq!(
                private_alone.albedo[index], ALBEDO,
                "private ALONE albedo at {index}"
            );
            assert_eq!(
                shared_alone.albedo[index], ALBEDO,
                "shared ALONE albedo at {index}"
            );
            if classify(shared_stock.depth[index], shared_alone.depth[index])
                .is_some_and(|r| matches!(r, DepthRegion::Behind))
                && private_no_card.albedo[index] == ALBEDO
            {
                private_behind += 1;
            }
        }
    }
    assert!(
        interior > 0,
        "private/shared ALONE have no interior comparison pixels"
    );
    assert!(
        private_behind > 0,
        "private NO_CARD did not retain ALBEDO behind stock"
    );
}

#[test]
fn frame_depth_occlusion() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = context();
    check_position(
        &context,
        [-457, 0, 2000],
        [DepthRegion::Behind, DepthRegion::RouteOnly],
    );
    check_position(
        &context,
        [727, 0, 0],
        [DepthRegion::Front, DepthRegion::RouteOnly],
    );
    assert_private_reference(&context);
}

pub(super) fn plan_shared(
    renderer: &mut crate::shadows::ShadowedScene,
    context: &GpuContext,
    source: &AttachmentView,
    size: [u32; 2],
) -> Result<(), FrameError> {
    let mut pass = PassDeclaration::new(PassSlot::DepthNormalPrepass);
    pass.depth = Some(AttachmentDeclaration {
        resource: source.resource(),
        format: source.format(),
        size,
        samples: 1,
        load: AttachmentLoad::ClearDepth(1.0),
        store: wgpu::StoreOp::Store,
        read_only: false,
    });
    renderer.scene_mut().plan_route(
        context.device(),
        &crate::draw::deferred::GbufferFrame {
            size,
            depth: Some(source.clone()),
        },
        &mut vec![pass],
        &mut vec![source.clone()],
        &mut FeatureDeclaration {
            passes: Vec::new(),
            effects: Vec::new(),
        },
    )
}
pub(super) fn failed_resize_keeps_slot(
    renderer: &mut crate::shadows::ShadowedScene,
    context: &GpuContext,
    source: &AttachmentView,
    retained: &wgpu::Texture,
) {
    let mut mismatched = PassDeclaration::new(PassSlot::DepthNormalPrepass);
    mismatched.depth = Some(AttachmentDeclaration {
        resource: source.resource(),
        format: source.format(),
        size: [16, 8],
        samples: 1,
        load: AttachmentLoad::ClearDepth(1.0),
        store: wgpu::StoreOp::Store,
        read_only: false,
    });
    let failed = renderer.scene_mut().plan_route(
        context.device(),
        &crate::draw::deferred::GbufferFrame {
            size: [16, 8],
            depth: Some(source.clone()),
        },
        &mut vec![mismatched],
        &mut vec![source.clone()],
        &mut FeatureDeclaration {
            passes: Vec::new(),
            effects: Vec::new(),
        },
    );
    assert!(failed.is_err(), "bad shared resize unexpectedly succeeded");
    assert_eq!(
        renderer.scene_mut().route_texture("albedo").unwrap(),
        *retained,
        "failed resize replaced the route color"
    );
}

fn seed_private(
    context: &GpuContext,
    scene: &RenderScene,
    route: &crate::draw::DeferredRoute,
) -> (crate::shadows::ShadowedScene, crate::draw::DeferredSlot) {
    let mut renderer = make_renderer(context, scene);
    let (initial_slot, _) = route.shared_slot();
    renderer
        .scene_mut()
        .set_deferred_route_with_slot(Some(route.clone()), Some(initial_slot));
    renderer
        .scene_mut()
        .plan_gbuffer(
            context.device(),
            [8, 8],
            &mut Vec::new(),
            &mut Vec::new(),
            &mut FeatureDeclaration {
                passes: Vec::new(),
                effects: Vec::new(),
            },
        )
        .unwrap();
    assert_eq!(
        renderer.scene_mut().gbuffer_textures().len(),
        2,
        "private depth was not seeded"
    );
    let slot = renderer.scene_mut().deferred_slot().unwrap();
    (renderer, slot)
}

#[test]
fn frame_depth_slot_transition_and_failed_resize_preserve_seeded_targets() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = context();
    let scene = mixed_scene_at(Members::ALONE, [-457, 0, 2000]);
    let route = route();
    let (mut renderer, slot) = seed_private(&context, &scene, &route);
    renderer
        .scene_mut()
        .set_deferred_route_with_slot(Some(route.clone().with_frame_depth()), Some(slot.clone()));
    let source = frame_depth_source(&context);
    let result = plan_shared(&mut renderer, &context, &source, [8, 8]);
    assert!(
        result.is_ok(),
        "shared route must keep the seeded slot: {result:?}"
    );
    assert_eq!(
        renderer.scene_mut().gbuffer_textures().len(),
        1,
        "shared slot retained its private depth"
    );
    let retained = renderer.scene_mut().route_texture("albedo").unwrap();
    failed_resize_keeps_slot(&mut renderer, &context, &source, &retained);
    let recovered = plan_shared(&mut renderer, &context, &source, [8, 8]);
    assert!(
        recovered.is_ok(),
        "old-size plan after failed resize must succeed: {recovered:?}"
    );

    renderer
        .scene_mut()
        .set_deferred_route_with_slot(Some(route.with_depth_target("named depth")), Some(slot));
    renderer
        .scene_mut()
        .plan_gbuffer(
            context.device(),
            [8, 8],
            &mut Vec::new(),
            &mut Vec::new(),
            &mut FeatureDeclaration {
                passes: Vec::new(),
                effects: Vec::new(),
            },
        )
        .unwrap();
    assert!(
        renderer.scene_mut().route_texture("named depth").is_some(),
        "named route did not receive its slot"
    );
}

#[test]
fn frame_depth_cache_switch() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = context();
    let scene = mixed_scene_at(Members::ALONE, [-457, 0, 2000]);
    let view = super::super::impostor::camera();
    let mut renderer = make_renderer(&context, &scene);
    renderer.set_depth_fitting(&context, None).unwrap();
    renderer.scene_mut().set_deferred_route(Some(route()));
    let mut frame = FrameRenderer::hdr(
        &context,
        [view.viewport().width, view.viewport().height],
        crate::offscreen::OffscreenTarget::COLOR_FORMAT,
        1,
        worldrunner_render_post::ToneMap::Reinhard,
        scene.effects(),
    )
    .unwrap();
    let color = AttachmentView::new(
        ResourceRef::new("scene color"),
        frame.targets().scene().texture(),
    )
    .unwrap();
    let depth = AttachmentView::new(
        ResourceRef::new("scene depth"),
        frame.targets().depth().texture(),
    )
    .unwrap();
    let attachments = ColorDepth {
        color: &color,
        depth: &depth,
    };
    // The first frame also draws the shadow cascades, so the plan repeats from the second on.
    for _ in 0..3 {
        super::super::render_views(&mut renderer, &mut frame, &context, &view, attachments)
            .unwrap();
    }
    let warm = frame.stock_plan_statistics();
    assert!(warm.reuses > 0, "warm plan did not reuse its binding");
    renderer
        .scene_mut()
        .set_deferred_route(Some(route().with_frame_depth()));
    let result =
        super::super::render_views(&mut renderer, &mut frame, &context, &view, attachments);
    assert!(
        result.is_ok(),
        "frame-depth cache switch draw must succeed: {result:?}"
    );
    let _ = crate::compositor::plan_trace::take();
    let switched = frame.stock_plan_statistics();
    assert!(
        switched.rebuilds > warm.rebuilds,
        "frame-depth option did not rebuild the stock plan"
    );
    super::super::render_views(&mut renderer, &mut frame, &context, &view, attachments).unwrap();
    assert_every_gbuffer_loads_the_prepass(&crate::compositor::plan_trace::take());
}

/// The prepass depth is named for the texture it shares, so each plan's own prepass names it.
fn assert_every_gbuffer_loads_the_prepass(trace: &[crate::compositor::plan_trace::SubmittedPlan]) {
    let depth_of = |plan: &crate::compositor::plan_trace::SubmittedPlan, slot: &str| {
        plan.passes
            .iter()
            .find(|pass| pass.starts_with(slot))
            .and_then(|pass| pass.rsplit_once(" / "))
            .and_then(|(_, depth)| depth.rsplit_once(':'))
            .map(|(name, load)| (name.to_owned(), load.to_owned()))
    };
    let mut gbuffers = 0;
    for plan in trace {
        let Some((name, load)) = depth_of(plan, "DeferredGbuffer#0 ") else {
            continue;
        };
        gbuffers += 1;
        let prepass = depth_of(plan, "DepthNormalPrepass#0 ").map(|(name, _)| name);
        assert_eq!(
            (Some(name), load.as_str()),
            (prepass, "L"),
            "every shared G-buffer pass must load the prepass depth: {plan:?}"
        );
    }
    assert!(gbuffers > 0, "shared trace has no DeferredGbuffer#0 pass");
}

#[test]
fn frame_depth_unshadowed_encode_scene() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = context();
    let source = super::super::shadowed_capture::with_prepass(
        &super::super::declared_casters::declared_scene(),
    );
    let view = super::super::impostor::camera();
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
        &source,
        &pipelines,
    )
    .unwrap();
    gpu.set_game_material_programs(&super::super::declared_casters::programs(0))
        .unwrap();
    gpu.set_deferred_route(Some(route().with_frame_depth()));
    let mut frame = super::super::shadowed_capture::frame(&context, &source, &view);
    gpu.register_deferred_route(&mut frame);
    let color = AttachmentView::new(
        ResourceRef::new("scene color"),
        frame.targets().scene().texture(),
    )
    .unwrap();
    let depth = AttachmentView::new(
        ResourceRef::new("scene depth"),
        frame.targets().depth().texture(),
    )
    .unwrap();
    let _ = crate::compositor::plan_trace::take();
    let mut encoder = context.submission().begin(context.device()).unwrap();
    let _ = crate::compositor::plan_trace::take();
    let result = frame.encoding().encode_scene(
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
        "unshadowed frame-depth encoding must succeed: {result:?}"
    );
    encoder.finish().submit().unwrap().index().unwrap();
    assert_unshadowed_products(&context, &gpu);
}

fn assert_unshadowed_products(context: &GpuContext, gpu: &crate::draw::SceneGpu) {
    let texture = gpu.gbuffer_texture(0).expect("shared albedo target");
    assert!(
        read_rgba8(context, &texture).contains(&ALBEDO),
        "unshadowed G-buffer has no visible ALBEDO"
    );
    assert_every_gbuffer_loads_the_prepass(&crate::compositor::plan_trace::take());
}
