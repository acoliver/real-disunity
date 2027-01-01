//! The deferred lighting pass reads the frame's shadow cascades, and neutral ones without them.
use super::declared_casters::{declared_scene, programs};
use super::deferred_gbuffer::{ALBEDO, read_rgba8, route};
use super::deferred_plain::render_plain;
use super::fixture::{settings, view};
use super::*;
use crate::offscreen::OffscreenTarget;
use std::sync::Arc;
use worldrunner_render_post::BufferReadback;
use worldrunner_render_program::binding::{
    BindingAddress, BindingSource, EngineSemantic, ResourceBinding, ResourceKind, ResourceLayout,
};
use worldrunner_render_program::module::StageSource;

/// Red: the bound cascade array has as many layers as the uniform has cascades (one for none).
/// Green: a quarter of the cascade count. Blue: a depth comparison of 0.5 against layer 0.
const PROBE: &str = "
struct ShadowMatrices {
    view_projection: array<mat4x4<f32>, 4>,
    depth_bias: vec4<f32>,
    split_distance: vec4<f32>,
    view_depth: vec4<f32>,
    params: vec4<f32>,
    shape: vec4<f32>,
}
@group(1) @binding(0) var cascades: texture_depth_2d_array;
@group(1) @binding(1) var compare: sampler_comparison;
@group(1) @binding(2) var<uniform> shadow: ShadowMatrices;
@fragment fn fs_light() -> @location(0) vec4<f32> {
    let layers = f32(textureNumLayers(cascades));
    let consistent = select(0.0, 1.0, layers == max(shadow.params.x, 1.0));
    let lit = textureSampleCompareLevel(cascades, compare, vec2<f32>(0.5, 0.5), 0, 0.5);
    return vec4<f32>(consistent, shadow.params.x / 4.0, lit, 1.0);
}";

fn binding(index: u32, semantic: &str, kind: ResourceKind) -> ResourceBinding {
    ResourceBinding {
        at: BindingAddress {
            set: 1,
            binding: index,
        },
        source: BindingSource::Engine(EngineSemantic::named(semantic)),
        visibility: wgpu::ShaderStages::FRAGMENT,
        kind,
    }
}

fn probe_route() -> crate::draw::DeferredRoute {
    use crate::draw::deferred::lighting_inputs::{
        SHADOW_CASCADES, SHADOW_MATRICES, SHADOW_SAMPLER,
    };
    let cascades = ResourceKind::Texture {
        dimension: wgpu::TextureViewDimension::D2Array,
        sample: wgpu::TextureSampleType::Depth,
        multisampled: false,
    };
    route().with_lighting(
        StageSource::Wgsl(Arc::from(PROBE)),
        "fs_light",
        ResourceLayout::new(vec![
            binding(0, SHADOW_CASCADES, cascades),
            binding(
                1,
                SHADOW_SAMPLER,
                ResourceKind::Sampler(wgpu::SamplerBindingType::Comparison),
            ),
            binding(2, SHADOW_MATRICES, ResourceKind::Uniform { min_size: 336 }),
        ]),
    )
}

/// The lit colour of each texel the declared quad covers.
fn covered(image: &[[u8; 4]], albedo: &[[u8; 4]]) -> Vec<[u8; 4]> {
    assert!(albedo.contains(&ALBEDO), "the declared quad draws");
    albedo
        .iter()
        .zip(image)
        .filter(|(texel, _)| **texel == ALBEDO)
        .map(|(_, pixel)| *pixel)
        .collect()
}

/// After tone mapping, a channel of 1 reads at least half scale and a channel of 0 reads 0.
fn on(value: u8) -> bool {
    value >= 125
}

fn off(value: u8) -> bool {
    value <= 2
}

fn probe_renderer(context: &GpuContext) -> ShadowedScene {
    let mut renderer = shadowed(context, &declared_scene(), settings()).unwrap();
    let gpu = renderer.scene_mut();
    gpu.set_game_material_programs(&programs(0)).unwrap();
    gpu.set_deferred_route(Some(probe_route()));
    renderer
}

fn lit_frame(renderer: &mut ShadowedScene, context: &GpuContext, view: &SceneView) -> Vec<[u8; 4]> {
    let mut target = OffscreenTarget::new(context.device(), view.viewport()).unwrap();
    let mut scheduler = crate::compositor::FrameRenderer::new(context.device());
    render_target(renderer, &mut scheduler, context, view, &target).unwrap();
    let image = target.read_rgba8(context).unwrap();
    let pixels: Vec<[u8; 4]> = image
        .pixels
        .chunks_exact(4)
        .map(|texel| [texel[0], texel[1], texel[2], texel[3]])
        .collect();
    let albedo = renderer.scene_mut().gbuffer_texture(0).unwrap();
    covered(&pixels, &read_rgba8(context, &albedo))
}

fn cascade_count(renderer: &ShadowedScene) -> usize {
    renderer
        .cascade_refresh_states()
        .iter()
        .filter(|state| state.last_frame().is_some())
        .count()
}

/// The matrices uniform as floats.
fn matrices(context: &GpuContext, renderer: &mut ShadowedScene) -> Vec<f32> {
    let buffer = renderer.scene_mut().deferred_shadow_matrices().unwrap();
    let mut encoder = context.submission().begin(context.device()).unwrap();
    let mut readback = BufferReadback::new(context.device(), 336, 4096).unwrap();
    readback.encode(&mut encoder, &buffer).unwrap();
    let submission = encoder.finish().submit().unwrap();
    readback
        .read_encoded(context.device(), Some(submission.index().unwrap()))
        .unwrap()
        .chunks_exact(4)
        .map(|word| f32::from_le_bytes([word[0], word[1], word[2], word[3]]))
        .collect()
}

#[test]
fn the_plain_lighting_pass_reads_neutral_cascades_that_light_everything() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = context();
    let (image, albedo) = render_plain(&context, Some(probe_route()));
    let lit = covered(&image, &albedo.unwrap());
    assert!(
        lit.iter()
            .all(|pixel| on(pixel[0]) && off(pixel[1]) && on(pixel[2])),
        "one neutral layer, no cascades, every comparison lit: {:?}",
        lit.first()
    );
}

#[test]
fn the_shadowed_lighting_pass_reads_the_frames_cascades() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = context();
    let mut renderer = probe_renderer(&context);
    let lit = lit_frame(&mut renderer, &context, &view());
    let count = cascade_count(&renderer);
    assert!(count > 0, "the fixture renders cascades");
    assert!(
        lit.iter().all(|pixel| on(pixel[0]) && !off(pixel[1])),
        "the bound array and the uniform agree on {count} cascades: {:?}",
        lit.first()
    );
}

#[test]
fn the_shadow_uniform_follows_the_cascades_every_frame() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = context();
    let mut renderer = probe_renderer(&context);
    let frame = |view: &SceneView, renderer: &mut ShadowedScene| {
        lit_frame(renderer, &context, view);
        let floats = matrices(&context, renderer);
        let first = renderer.cascade_refresh_states()[0].matrix().unwrap();
        assert_eq!(&floats[..16], &first.to_cols_array()[..]);
        assert_eq!(
            floats[76].to_bits(),
            f32::from(u8::try_from(cascade_count(renderer)).unwrap()).to_bits(),
            "params.x is the cascade count"
        );
        floats
    };
    let before = frame(&view(), &mut renderer);
    renderer
        .set_settings(
            &context,
            DirectionalShadowSettings {
                focus_meters: glam::Vec3::new(1.5, 1.0, 0.5),
                ..settings()
            },
        )
        .unwrap();
    let after = frame(&view(), &mut renderer);
    assert_ne!(
        before[..16],
        after[..16],
        "the moved focus refits cascade 0"
    );
}

#[test]
fn switching_shadows_off_binds_the_neutral_cascades() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = context();
    let mut renderer = probe_renderer(&context);
    lit_frame(&mut renderer, &context, &view());
    renderer.set_shadows_enabled(false);
    let lit = lit_frame(&mut renderer, &context, &view());
    assert!(
        lit.iter()
            .all(|pixel| on(pixel[0]) && off(pixel[1]) && on(pixel[2])),
        "the set rebinds one neutral layer with the zero-cascade uniform: {:?}",
        lit.first()
    );
}
