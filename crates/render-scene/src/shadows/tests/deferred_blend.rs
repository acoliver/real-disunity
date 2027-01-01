use super::declared_casters::{declared_scene, programs};
use super::deferred_gbuffer::{ALBEDO, read_rgba8, route};
use super::fixture::{object, settings, view};
use super::*;
use std::sync::Arc;
use worldrunner_render_plan::{SceneBlend, SceneBlendKind, TexelFormat};
use worldrunner_render_program::binding::{
    BindingAddress, BindingSource, EngineSemantic, ResourceBinding, ResourceKind, ResourceLayout,
};
use worldrunner_render_program::module::StageSource;

const BLEND_ALPHA: u32 = 500_000;
const LIGHTING_WGSL: &str = "\n@group(1) @binding(0) var albedo: texture_2d<f32>;\n@fragment fn fs_light(@builtin(position) at: vec4<f32>) -> @location(0) vec4<f32> {\n    return vec4<f32>(textureLoad(albedo, vec2<i32>(at.xy), 0).rgb * 4.0, 1.0);\n}\n";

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

const BLEND_COLOR: [u8; 4] = [240, 32, 16, 255];

fn blended_scene() -> RenderScene {
    let source = declared_scene();
    let mut textures = source.resources().textures().to_vec();
    textures.push(SceneTexture::Texels {
        format: TexelFormat::Rgba8Unorm,
        color_space: TextureColorSpace::Linear,
        width: 1,
        height: 1,
        mips: 1,
        bytes: BLEND_COLOR.into(),
    });
    let mut materials = source.resources().materials().to_vec();
    materials.push(
        SceneMaterial::new(SceneMaterialParts {
            albedo: TextureHandle::from_raw(2),
            normal: None,
            roughness_metallic: None,
            ambient_occlusion: None,
            self_illumination: None,
            roughness_micro: 1_000_000,
            metalness_micro: 0,
            alpha_mode: SceneAlphaMode::Blend(SceneBlend::new(SceneBlendKind::Straight)),
            double_sided: true,
        })
        .unwrap()
        .with_alpha_factor(BLEND_ALPHA)
        .unwrap(),
    );
    let mut objects = source.geometry().objects().to_vec();
    objects.push(object([150, 0, 1_100], 2, 2));
    let geometry = SceneGeometry::new(
        [
            source.geometry().meshes().to_vec(),
            vec![super::fixture::quad(300)],
        ]
        .concat(),
        objects,
    )
    .unwrap()
    .with_declared_formats(vec![DeclaredVertexFormat {
        name: "position".into(),
        skinned: false,
        stride: 12,
        attributes: vec![DeclaredAttribute {
            location: 0,
            offset: 0,
            format: AttributeFormat::Float32x3,
        }],
    }])
    .unwrap();
    RenderScene::new(SceneParts {
        resources: SceneResources::new(textures, materials).unwrap(),
        geometry,
        terrain: None,
        effects: source.effects().cloned(),
    })
    .unwrap()
}

fn render_plain(
    context: &GpuContext,
    scene: &RenderScene,
    route: Option<crate::draw::DeferredRoute>,
) -> (Vec<[u8; 4]>, Option<Vec<[u8; 4]>>) {
    let mut target = OffscreenTarget::new(context.device(), view().viewport()).unwrap();
    let pipelines = crate::renderer::ScenePipelines::new(
        context.device(),
        crate::renderer::ScenePipelineOptions::new(OffscreenTarget::SCENE_FORMAT, 1),
    )
    .unwrap();
    let mut gpu = crate::draw::SceneGpu::upload(
        context.device(),
        context.submission(),
        crate::draw::PreparedScene::new(scene).unwrap(),
        &pipelines,
        None,
    )
    .unwrap();
    gpu.set_game_material_programs(&programs(0)).unwrap();
    gpu.set_deferred_route(route);
    gpu.set_frame(
        context.submission(),
        crate::frame::FrameUniform::new(&view(), scene.effects()).unwrap(),
    );
    let image = target.render(context, &mut gpu, &pipelines).unwrap();
    let pixels = image
        .pixels
        .chunks_exact(4)
        .map(|p| [p[0], p[1], p[2], p[3]])
        .collect();
    let albedo = gpu
        .gbuffer_texture(0)
        .map(|texture| read_rgba8(context, &texture));
    (pixels, albedo)
}

fn render_shadowed(
    context: &GpuContext,
    scene: &RenderScene,
    route: Option<crate::draw::DeferredRoute>,
) -> (Vec<[u8; 4]>, Option<Vec<[u8; 4]>>) {
    let mut renderer = shadowed(context, scene, settings()).unwrap();
    renderer
        .scene_mut()
        .set_game_material_programs(&programs(0))
        .unwrap();
    renderer.scene_mut().set_deferred_route(route);
    let mut target = OffscreenTarget::new(context.device(), view().viewport()).unwrap();
    let mut scheduler = crate::compositor::FrameRenderer::new(context.device());
    render_target(&mut renderer, &mut scheduler, context, &view(), &target).unwrap();
    let image = target.read_rgba8(context).unwrap();
    let pixels = image
        .pixels
        .chunks_exact(4)
        .map(|p| [p[0], p[1], p[2], p[3]])
        .collect();
    let albedo = renderer
        .scene_mut()
        .gbuffer_texture(0)
        .map(|texture| read_rgba8(context, &texture));
    (pixels, albedo)
}

#[test]
fn plain_deferred_blend_composes_over_declared_lighting_and_preserves_forward_regions() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = context();
    let base = declared_scene();
    let blended = blended_scene();
    let (lit_only, gbuffer) = render_plain(&context, &base, Some(lit_route()));
    let (forward_base, _) = render_plain(&context, &base, None);
    let (without_route, _) = render_plain(&context, &blended, None);
    let (actual, _) = render_plain(&context, &blended, Some(lit_route()));
    let coverage = gbuffer
        .unwrap()
        .iter()
        .map(|&pixel| pixel == ALBEDO)
        .collect::<Vec<_>>();
    let mut overlap = 0;
    let mut lit_only_pixels = 0;
    let mut blend_only = 0;
    for i in 0..actual.len() {
        let declared = coverage[i];
        let blend = without_route[i] != forward_base[i];
        if declared && blend {
            overlap += 1;
            assert_ne!(actual[i], lit_only[i], "blend missing over lit texel {i}");
            assert_same_blend(
                [actual[i], without_route[i], lit_only[i], forward_base[i]],
                &format!("overlap {i}"),
            );
        } else if declared {
            lit_only_pixels += 1;
            assert_eq!(actual[i], lit_only[i], "lit-only texel {i}");
        } else if blend {
            blend_only += 1;
            assert_eq!(actual[i], without_route[i], "blend-only texel {i}");
        }
    }
    assert!(overlap > 8, "overlap texels: {overlap}");
    assert!(lit_only_pixels > 8, "lit-only texels: {lit_only_pixels}");
    assert!(blend_only > 8, "blend-only texels: {blend_only}");
}

#[test]
fn shadowed_deferred_blend_composes_over_declared_lighting_and_preserves_lit_only_texels() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = context();
    let base = declared_scene();
    let blended = blended_scene();
    let (lit_only, gbuffer) = render_shadowed(&context, &base, Some(lit_route()));
    let (forward_base, _) = render_shadowed(&context, &base, None);
    let (without_route, _) = render_shadowed(&context, &blended, None);
    let (actual, _) = render_shadowed(&context, &blended_scene(), Some(lit_route()));
    let covered = gbuffer
        .unwrap()
        .iter()
        .map(|&pixel| pixel == ALBEDO)
        .collect::<Vec<_>>();
    let mut overlap = 0;
    let mut unchanged = 0;
    for i in 0..actual.len() {
        let blend = without_route[i] != forward_base[i];
        if covered[i] && blend {
            overlap += 1;
            assert_ne!(actual[i], lit_only[i], "shadowed blend missing at {i}");
            assert_same_blend(
                [actual[i], without_route[i], lit_only[i], forward_base[i]],
                &format!("shadowed overlap {i}"),
            );
        } else if covered[i] {
            unchanged += 1;
            assert_eq!(actual[i], lit_only[i], "shadowed lit-only texel {i}");
        } else if actual[i] != without_route[i] {
            assert_eq!(actual[i], without_route[i], "shadowed forward texel {i}");
        }
    }
    assert!(overlap > 8, "overlap texels: {overlap}");
    assert!(unchanged > 8, "lit-only texels: {unchanged}");
}

/// The same blend over two destinations: the overlap texel blends the stock source over the
/// lit colour, where the route-less render blends it over the forward colour. Blending happens
/// in linear scene colour before the monotonic output transform, so for every channel the
/// overlap moves from the route-less result in the direction the lit colour moves from the
/// forward one, and stays equal where they are equal. `texels` is overlap, route-less, lit-only
/// and forward.
fn assert_same_blend(texels: [[u8; 4]; 4], label: &str) {
    let [overlap, routeless, lit, forward] = texels;
    for channel in 0..3 {
        let (o, r) = (overlap[channel], routeless[channel]);
        let holds = match lit[channel].cmp(&forward[channel]) {
            std::cmp::Ordering::Greater => o.saturating_add(1) >= r,
            std::cmp::Ordering::Less => o <= r.saturating_add(1),
            std::cmp::Ordering::Equal => o.abs_diff(r) <= 1,
        };
        assert!(
            holds,
            "{label} channel {channel}: overlap {overlap:?}, route-less {routeless:?}, lit {lit:?}, forward {forward:?}"
        );
    }
}
