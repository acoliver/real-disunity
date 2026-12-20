//! The plain stock plan, with no shadows, takes the same deferred route as the shadowed plan:
//! declared materials are drawn into the G-buffer and shaded by the game's lighting program,
//! and the forward scene composes over them by depth. Without a route the plain frame is
//! exactly the frame it was before.
use super::declared_casters::{declared_scene, programs};
use super::deferred_gbuffer::{ALBEDO, read_rgba8, route};
use super::fixture::view;
use super::*;
use std::sync::Arc;
use worldrunner_render_program::binding::{
    BindingAddress, BindingSource, EngineSemantic, ResourceBinding, ResourceKind, ResourceLayout,
};
use worldrunner_render_program::module::StageSource;

/// Lights each covered texel with four times its albedo, so the result differs from any colour
/// the forward scene draws there.
const LIGHTING_WGSL: &str = "
@group(1) @binding(0) var albedo: texture_2d<f32>;
@fragment fn fs_light(@builtin(position) at: vec4<f32>) -> @location(0) vec4<f32> {
    return vec4<f32>(textureLoad(albedo, vec2<i32>(at.xy), 0).rgb * 4.0, 1.0);
}
";

fn lit_route() -> crate::draw::DeferredRoute {
    route().with_lighting(
        StageSource::Wgsl(Arc::from(LIGHTING_WGSL)),
        "fs_light",
        ResourceLayout::new(vec![ResourceBinding {
            at: BindingAddress { set: 1, binding: 0 },
            source: BindingSource::Engine(EngineSemantic::named("deferred.albedo")),
            visibility: wgpu::ShaderStages::FRAGMENT,
            kind: ResourceKind::Texture {
                dimension: wgpu::TextureViewDimension::D2,
                sample: wgpu::TextureSampleType::Float { filterable: false },
                multisampled: false,
            },
        }]),
    )
}

/// One plain (unshadowed) frame of the declared scene with `route`, as the offscreen capture
/// draws it, and the G-buffer albedo when the route planned one.
pub(super) fn render_plain(
    context: &GpuContext,
    route: Option<crate::draw::DeferredRoute>,
) -> (Vec<[u8; 4]>, Option<Vec<[u8; 4]>>) {
    let scene = declared_scene();
    let mut target = OffscreenTarget::new(context.device(), view().viewport()).unwrap();
    let pipelines = crate::renderer::ScenePipelines::new(
        context.device(),
        crate::renderer::ScenePipelineOptions::new(OffscreenTarget::SCENE_FORMAT, 1),
    )
    .unwrap();
    let mut gpu = crate::draw::SceneGpu::upload(
        context.device(),
        context.submission(),
        crate::draw::PreparedScene::new(&scene).unwrap(),
        &pipelines,
        None,
    )
    .unwrap();
    gpu.set_game_material_programs(&programs(0)).unwrap();
    gpu.set_deferred_route(route);
    let frame = crate::frame::FrameUniform::new(&view(), scene.effects()).unwrap();
    gpu.set_frame(context.submission(), frame);
    let image = target.render(context, &mut gpu, &pipelines).unwrap();
    let image = image
        .pixels
        .chunks_exact(4)
        .map(|texel| [texel[0], texel[1], texel[2], texel[3]])
        .collect();
    let albedo = gpu
        .gbuffer_texture(0)
        .map(|texture| read_rgba8(context, &texture));
    (image, albedo)
}

#[test]
fn the_plain_plan_lights_the_covered_texels_and_leaves_the_rest_to_the_forward_scene() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = context();
    let (forward, no_gbuffer) = render_plain(&context, None);
    assert!(
        no_gbuffer.is_none(),
        "a plain frame without a route plans no G-buffer"
    );
    let (deferred, albedo) = render_plain(&context, Some(lit_route()));
    let covered: Vec<bool> = albedo
        .expect("the plain plan schedules the route's G-buffer")
        .iter()
        .map(|&texel| texel == ALBEDO)
        .collect();
    let lit: Vec<[u8; 4]> = (0..covered.len())
        .filter(|&i| covered[i])
        .map(|i| deferred[i])
        .collect();
    assert!(
        lit.len() > 16,
        "the declared quad covers {} texels",
        lit.len()
    );
    assert!(
        lit.iter().all(|&texel| texel == lit[0]),
        "every covered texel is lit alike"
    );
    assert!(
        (0..covered.len()).all(|i| !covered[i] || deferred[i] != forward[i]),
        "a covered texel kept its forward colour, so the lighting pass did not run"
    );
    let changed = (0..covered.len())
        .filter(|&i| !covered[i] && deferred[i] != forward[i])
        .count();
    assert_eq!(changed, 0, "uncovered texels the route changed");
}

#[test]
fn deferred_route_added_after_a_cached_frame_plans_gbuffer_and_lighting() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = context();
    let scene = declared_scene();
    let mut renderer = shadowed(&context, &scene, settings()).unwrap();
    renderer
        .scene_mut()
        .set_game_material_programs(&programs(0))
        .unwrap();
    let mut target = OffscreenTarget::new(context.device(), view().viewport()).unwrap();
    let mut scheduler = crate::compositor::FrameRenderer::new(context.device());

    render_target(&mut renderer, &mut scheduler, &context, &view(), &target).unwrap();
    let forward = target.read_rgba8(&context).unwrap();
    renderer.scene_mut().set_deferred_route(Some(lit_route()));
    render_target(&mut renderer, &mut scheduler, &context, &view(), &target).unwrap();

    let albedo = renderer.scene_mut().gbuffer_texture(0).unwrap();
    assert_eq!(albedo.format(), wgpu::TextureFormat::Rgba8Unorm);
    let deferred = target.read_rgba8(&context).unwrap();
    assert!(
        forward.pixels != deferred.pixels,
        "the deferred route changes covered pixels through its lighting pass"
    );
    assert!(scheduler.stock_plan_statistics().rebuilds >= 2);
}

#[test]
fn changed_deferred_target_format_rebuilds_the_cached_plan() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = context();
    let scene = declared_scene();
    let mut renderer = shadowed(&context, &scene, settings()).unwrap();
    renderer
        .scene_mut()
        .set_game_material_programs(&programs(0))
        .unwrap();
    let target = OffscreenTarget::new(context.device(), view().viewport()).unwrap();
    let mut scheduler = crate::compositor::FrameRenderer::new(context.device());

    renderer.scene_mut().set_deferred_route(Some(route()));
    render_target(&mut renderer, &mut scheduler, &context, &view(), &target).unwrap();
    renderer
        .scene_mut()
        .set_deferred_route(Some(crate::draw::DeferredRoute::new(vec![(
            "albedo",
            wgpu::TextureFormat::Rgba16Float,
        )])));
    render_target(&mut renderer, &mut scheduler, &context, &view(), &target).unwrap();

    let albedo = renderer.scene_mut().gbuffer_texture(0).unwrap();
    assert_eq!(albedo.format(), wgpu::TextureFormat::Rgba16Float);
    assert!(scheduler.stock_plan_statistics().rebuilds >= 2);
}
