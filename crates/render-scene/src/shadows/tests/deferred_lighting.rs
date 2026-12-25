//! The engine lighting pass of a deferred route shades the covered G-buffer texels with the
//! game's lighting program, and Opaque composes the forward scene over them by depth.
use super::declared_casters::{declared_scene, programs};
use super::deferred_gbuffer::{ALBEDO, read_rgba8, route};
use super::fixture::{settings, view};
use super::*;
use std::sync::Arc;
use worldrunner_render_gpu::census::ResourceClass;
use worldrunner_render_program::binding::{
    BindingAddress, BindingSource, EngineSemantic, ResourceBinding, ResourceKind, ResourceLayout,
};
use worldrunner_render_program::module::StageSource;

/// Lights each covered texel with four times its albedo, so the result is distinct from any
/// colour the forward scene draws there.
const LIGHTING_WGSL: &str = "
@group(1) @binding(0) var albedo: texture_2d<f32>;
@fragment fn fs_light(@builtin(position) at: vec4<f32>) -> @location(0) vec4<f32> {
    return vec4<f32>(textureLoad(albedo, vec2<i32>(at.xy), 0).rgb * 4.0, 1.0);
}
";

pub(super) fn lit_route() -> crate::draw::DeferredRoute {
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

/// The final image of one shadowed frame of the declared scene with `route`, and the G-buffer
/// albedo when the route planned one.
fn render(
    context: &GpuContext,
    scene: &RenderScene,
    route: Option<crate::draw::DeferredRoute>,
) -> (Vec<[u8; 4]>, Option<Vec<[u8; 4]>>) {
    let mut renderer = shadowed(context, scene, settings()).unwrap();
    let gpu = renderer.scene_mut();
    gpu.set_game_material_programs(&programs(0)).unwrap();
    gpu.set_deferred_route(route);
    let mut target = OffscreenTarget::new(context.device(), view().viewport()).unwrap();
    let mut scheduler = crate::compositor::FrameRenderer::hdr(
        context,
        [view().viewport().width, view().viewport().height],
        OffscreenTarget::COLOR_FORMAT,
        1,
        worldrunner_render_post::ToneMap::Reinhard,
        scene.effects(),
    )
    .unwrap();
    render_target(&mut renderer, &mut scheduler, context, &view(), &target).unwrap();
    let image = target.read_rgba8(context).unwrap();
    let image = image
        .pixels
        .chunks_exact(4)
        .map(|texel| [texel[0], texel[1], texel[2], texel[3]])
        .collect();
    let albedo = renderer
        .scene_mut()
        .gbuffer_texture(0)
        .map(|texture| read_rgba8(context, &texture));
    (image, albedo)
}

fn owner_bytes(census: &worldrunner_render_gpu::census::MemoryCensus, owner: &str) -> Option<u64> {
    census
        .snapshot()
        .owners()
        .iter()
        .find(|(name, _)| name == owner)
        .map(|(_, bytes)| *bytes)
}

fn lit_renderer(context: &GpuContext) -> ShadowedScene {
    let mut renderer = shadowed(context, &declared_scene(), settings()).unwrap();
    renderer
        .scene_mut()
        .set_game_material_programs(&programs(0))
        .unwrap();
    renderer.scene_mut().set_deferred_route(Some(lit_route()));
    renderer
}

fn render_lit_frame(context: &GpuContext, renderer: &mut ShadowedScene) {
    let target = OffscreenTarget::new(context.device(), view().viewport()).unwrap();
    let mut scheduler = crate::compositor::FrameRenderer::new(context.device());
    render_target(renderer, &mut scheduler, context, &view(), &target).unwrap();
}

#[test]
fn deferred_lighting_inputs_are_counted_by_the_census() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = context();
    let census = context.submission().census().clone();
    let mut renderer = lit_renderer(&context);
    render_lit_frame(&context, &mut renderer);

    assert_eq!(
        owner_bytes(&census, "deferred lighting matrices"),
        Some(336),
        "the matrices uniform is counted under its owner"
    );
    for neutral in ["cascades", "ssao", "cube"] {
        assert!(
            owner_bytes(&census, &format!("deferred lighting neutral {neutral}")).is_some(),
            "the neutral {neutral} texture is counted under its owner"
        );
    }
    assert!(census.snapshot().get(ResourceClass::Uniform) >= 336);
}

#[test]
fn deferred_lighting_inputs_refuse_when_the_census_has_no_room() {
    let _session = crate::test_support::SceneTestSession::acquire();
    // A device of its own, so the capacity below never touches the shared census other
    // parallel tests lower at the same time.
    let context = pollster::block_on(GpuContext::request_with_features_for_test(
        wgpu::Features::empty(),
    ))
    .expect("shadow GPU acceptance requires a real adapter/device; never skip");
    let census = context.submission().census().clone();
    let mut renderer = lit_renderer(&context);
    render_lit_frame(&context, &mut renderer);
    let matrices = owner_bytes(&census, "deferred lighting matrices").unwrap();
    let neutrals: u64 = ["cascades", "ssao", "cube"]
        .iter()
        .map(|name| owner_bytes(&census, &format!("deferred lighting neutral {name}")).unwrap())
        .sum();
    drop(renderer);

    let viewport = view().viewport();
    let target_bytes = u64::from(viewport.width) * u64::from(viewport.height) * 4 * 2;
    let mut fresh = lit_renderer(&context);
    let target = OffscreenTarget::new(context.device(), viewport).unwrap();
    // The dropped renderer's resources stay counted until its submission resolves. Counting them
    // as held would leave their bytes free for the lighting inputs once they are released.
    context.submission().wait_submitted().unwrap();
    context
        .device()
        .poll(wgpu::PollType::wait_indefinitely())
        .unwrap();
    let held = u64::try_from(census.snapshot().total()).unwrap();
    census.set_capacity(held + target_bytes + 1);
    let mut scheduler = crate::compositor::FrameRenderer::new(context.device());
    let error = render_target(&mut fresh, &mut scheduler, &context, &view(), &target)
        .expect_err("the lighting inputs exceed the remaining census capacity");
    let message = error.to_string();
    assert!(
        message.contains("deferred lighting matrices")
            || message.contains("deferred lighting neutral"),
        "{message}"
    );
    assert!(
        matrices + neutrals > 0,
        "the first frame held the lighting inputs"
    );
    census.set_capacity(u64::MAX);
}

#[test]
fn the_lighting_pass_shades_the_covered_texels_and_leaves_the_rest_to_the_forward_scene() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = context();
    let scene = declared_scene();
    let (forward, _) = render(&context, &scene, None);
    let (deferred, albedo) = render(&context, &scene, Some(lit_route()));
    let covered: Vec<bool> = albedo
        .expect("the route plans a G-buffer")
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
        "the forward scene drew over a lit texel"
    );
    let changed = (0..covered.len())
        .filter(|&i| !covered[i] && deferred[i] != forward[i])
        .count();
    assert_eq!(changed, 0, "uncovered texels the route changed");
}
