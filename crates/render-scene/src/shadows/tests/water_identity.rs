use super::*;
use crate::compositor::ColorDepth;
use crate::compositor::{FrameInput, PassPlan};
use crate::draw::PreparedScene;
use crate::shadows::ShadowedTarget;

#[test]
fn gpu_water_pcf5_keeps_ambient_shadow_input_byte_identical() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = context();
    let source = crate::water::water_source(true).replace(
        "vec4<f32>(color, 1.0)",
        "vec4<f32>(vec3<f32>(ambient_visibility), 1.0)",
    );
    for scene_path in [false, true] {
        let baseline = capture_source(&context, None, scene_path, false, Some(&source));
        let response = SceneWaterShadowResponse {
            filter: SceneWaterShadowFilter::WeightedPcf5,
            ..Default::default()
        };
        let actual = capture_source(&context, Some(response), scene_path, false, Some(&source));
        assert_eq!(
            actual, baseline,
            "scene={scene_path}: ambient input changed"
        );
    }
}

#[test]
fn gpu_water_pcf5_reduces_fine_scale_visibility_variance_in_both_paths() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = context();
    for scene_path in [false, true] {
        let baseline = capture(&context, None, scene_path, true);
        let response = SceneWaterShadowResponse {
            filter: SceneWaterShadowFilter::WeightedPcf5,
            ..Default::default()
        };
        let filtered = capture(&context, Some(response), scene_path, true);
        let before = visibility_energy(&baseline);
        let after = visibility_energy(&filtered);
        println!("scene={scene_path}, fine-scale energy: {before} -> {after}");
        assert!(before > 0.0 && after < before);
    }
}

fn visibility_energy(bytes: &[u8]) -> f64 {
    let values = bytes
        .chunks_exact(8)
        .map(|pixel| half::f16::from_le_bytes([pixel[0], pixel[1]]).to_f64())
        .collect::<Vec<_>>();
    (1..255)
        .flat_map(|y| (1..255).map(move |x| y * 256 + x))
        .map(|i| {
            (4.0 * values[i] - values[i - 1] - values[i + 1] - values[i - 256] - values[i + 256])
                .powi(2)
        })
        .sum()
}

/// The live water source with the shadow response taken out of the three places it reaches the
/// lit colour: the water's own visibility, the visibility terms of the surface lighting and the
/// limit on the disk highlight. What is left is the water as it lit before the response existed,
/// written over the live lighting rather than a stored copy of it.
fn source_without_the_shadow_response() -> String {
    let source = crate::water::water_source(true);
    let source = replace_once(
        &source,
        "    let ambient_visibility = raw_sunlight_visibility(input.world, normal);\n    let raw_visibility = water_shadow_visibility(input.world, normal, ambient_visibility);\n    let adjusted_visibility = direct_sunlight_visibility(raw_visibility);\n    let visibility = water_shadow_response(adjusted_visibility, water_shadow_depth(original_distance));",
        "    let visibility = sunlight_visibility(input.world, normal);",
    );
    let source = replace_once(
        &source,
        "scene_surface_lighting_with_visibility(input.world, normal, base_color,\n            vec3<f32>(roughness, water.terms.z, 1.0), lighting_f0,\n            SceneSurfaceVisibility(raw_visibility, ambient_visibility, visibility, water_shadow_disk_factor(adjusted_visibility)))",
        "scene_surface_lighting(input.world, normal, base_color,\n            vec3<f32>(roughness, water.terms.z, 1.0), lighting_f0)",
    );
    replace_once(
        &source,
        "water_shadow_disk(water_disk_highlight(normal, view, light, material_f0, roughness, visibility), adjusted_visibility)",
        "water_disk_highlight(normal, view, light, material_f0, roughness, visibility)",
    )
}

fn replace_once(source: &str, needle: &str, replacement: &str) -> String {
    assert_eq!(source.matches(needle).count(), 1, "{needle}");
    source.replace(needle, replacement)
}

#[test]
fn gpu_water_absent_response_preserves_base_colour_bytes() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = context();
    let without_response = source_without_the_shadow_response();
    for scene_path in [false, true] {
        let expected = capture_source(&context, None, scene_path, false, Some(&without_response));
        let actual = capture(&context, None, scene_path, false);
        assert!(
            expected
                .chunks_exact(8)
                .any(|pixel| pixel != &expected[..8]),
            "scene={scene_path}: the capture is blank"
        );
        assert_eq!(actual, expected, "scene={scene_path}");
    }
}

#[test]
fn gpu_water_specialized_neutral_is_identical_with_msaa_and_rippling_normals() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = context();
    for scene_path in [false, true] {
        for raw in [true, false] {
            let baseline = capture(&context, None, scene_path, raw);
            assert!(
                baseline
                    .chunks_exact(8)
                    .any(|pixel| pixel != &baseline[..8])
            );
            for offset in [
                SceneWaterShadowOffset::ShadingNormal,
                SceneWaterShadowOffset::GeometricNormal,
                SceneWaterShadowOffset::None,
            ] {
                let response = SceneWaterShadowResponse {
                    offset,
                    ..Default::default()
                };
                let actual = capture(&context, Some(response), scene_path, raw);
                let differences = baseline.iter().zip(&actual).filter(|(a, b)| a != b).count();
                assert_eq!(
                    differences, 0,
                    "scene={scene_path}, raw={raw}, offset={offset:?}"
                );
            }
        }
    }
}

fn source(response: Option<SceneWaterShadowResponse>, scene_path: bool) -> RenderScene {
    let base = scene(&[[0, 0, 1_000]], 600_000, None);
    let mut water = unsupported_water_body();
    water.height_millimeters = 1;
    water.east_min_millimeters = -3000;
    water.north_min_millimeters = -3000;
    water.east_extent_millimeters = 6000;
    water.north_extent_millimeters = 6000;
    water.material.direct_surface = true;
    water.material.normal = Some(TextureHandle::from_raw(
        u32::try_from(base.resources().textures().len()).unwrap(),
    ));
    water.material.shadow_response = response;
    let mut textures = base.resources().textures().to_vec();
    textures.push(SceneTexture::Texels {
        format: TexelFormat::Rg8Unorm,
        color_space: TextureColorSpace::Linear,
        width: 4,
        height: 1,
        mips: 1,
        bytes: vec![32, 128, 64, 128, 192, 128, 224, 128].into_boxed_slice(),
    });
    RenderScene::new(SceneParts {
        resources: SceneResources::new(textures, base.resources().materials().to_vec()).unwrap(),
        geometry: base.geometry().clone(),
        terrain: None,
        effects: Some(effects(water, scene_path)),
    })
    .unwrap()
}

fn effects(water: SceneWaterBody, scene_path: bool) -> SceneEffects {
    let mut effects = fixture::effects_parts(600_000);
    effects.sun.direction = SceneDirection::new([360_000, 480_000, 800_000]).unwrap();
    effects.shadows = SceneShadowCascades::new(vec![2_000, 4_000, 8_000, 16_000], 100_000)
        .unwrap()
        .with_sampling(SceneShadowSampling {
            caster_slope_bias_micro: 3_000,
            filter: SceneShadowFilter::Bilinear2,
            strength_micro: 800_000,
        })
        .unwrap();
    effects.water = Some(water);
    let convention = if scene_path {
        SceneSpecularConvention {
            roughness: SceneRoughnessRemap::LinearAlpha,
            visibility: SceneSpecularVisibility::SchlickSmith,
            occlusion: SceneSpecularOcclusion::RoughnessAware,
            direct_diffuse: SceneDirectDiffuse::LambertianPrepared,
            ..Default::default()
        }
    } else {
        SceneSpecularConvention::default()
    };
    SceneEffects::new(effects)
        .unwrap()
        .with_specular_convention(convention)
}

fn capture(
    context: &GpuContext,
    response: Option<SceneWaterShadowResponse>,
    scene_path: bool,
    raw: bool,
) -> Vec<u8> {
    capture_source(context, response, scene_path, raw, None)
}

fn capture_source(
    context: &GpuContext,
    response: Option<SceneWaterShadowResponse>,
    scene_path: bool,
    raw: bool,
    shader: Option<&str>,
) -> Vec<u8> {
    capture_shadow(context, response, scene_path, raw, shader, None)
}

pub(super) fn capture_shadow(
    context: &GpuContext,
    response: Option<SceneWaterShadowResponse>,
    scene_path: bool,
    raw: bool,
    shader: Option<&str>,
    shadow: Option<&wgpu::BindGroup>,
) -> Vec<u8> {
    use worldrunner_render_post::{FrameConfig, Readback, ToneMap};
    let source = source(response, scene_path);
    let view = view(&source);
    let mut frame = crate::compositor::FrameRenderer::hdr(
        context,
        [256, 256],
        OffscreenTarget::COLOR_FORMAT,
        4,
        ToneMap::Reinhard,
        source.effects(),
    )
    .unwrap();
    crate::water::shadow_probe::install_source(
        &frame,
        source.effects().unwrap().specular_convention(),
        raw,
        shader.map_or_else(|| crate::water::water_source(true), str::to_owned),
    );
    submit(context, &source, &view, &mut frame, shadow);
    Readback::new(
        context.device(),
        &worldrunner_render_gpu::census::MemoryCensus::new(),
        FrameConfig::new([256, 256], wgpu::TextureFormat::Rgba16Float, 1),
        1_000_000,
    )
    .unwrap()
    .read(
        context.device(),
        context.submission(),
        frame.targets().texture(),
    )
    .unwrap()
}

fn view(source: &RenderScene) -> SceneView {
    SceneView::new(
        crate::CameraPose {
            eye_millimeters: [2333, -4217, 6751],
            target_millimeters: [137, -259, 0],
        },
        *source.effects().unwrap().camera(),
        crate::Viewport {
            width: 256,
            height: 256,
        },
    )
    .unwrap()
}

fn submit(
    context: &GpuContext,
    source: &RenderScene,
    view: &SceneView,
    frame: &mut crate::compositor::FrameRenderer,
    shadow: Option<&wgpu::BindGroup>,
) {
    let mut renderer = ShadowedScene::new(
        context,
        PreparedScene::new(source).unwrap(),
        DirectionalShadowSettings {
            depth_bias: 0.0,
            normal_bias_meters: 0.0,
            ..settings()
        },
        ShadowedTarget::new(wgpu::TextureFormat::Rgba16Float, 4),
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
    let mut encoder = context.submission().begin(context.device()).unwrap();
    if let Some(shadow) = shadow {
        submit_binary(context, &renderer, view, frame, &mut encoder, shadow);
    } else {
        renderer
            .encode_with(
                context,
                view,
                ColorDepth {
                    color: &color,
                    depth: &depth,
                },
                &mut encoder,
                frame,
            )
            .unwrap();
    }
    frame.encode_resolve(&mut encoder);
    encoder.finish().submit().unwrap().index().unwrap();
}

fn submit_binary(
    context: &GpuContext,
    renderer: &ShadowedScene,
    view: &SceneView,
    frame: &mut crate::compositor::FrameRenderer,
    encoder: &mut wgpu::CommandEncoder,
    shadow: &wgpu::BindGroup,
) {
    use worldrunner_render_post::{AttachmentLoad, PassDeclaration, PassSlot};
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
    let mut pass = PassDeclaration::new(PassSlot::Opaque);
    let mut attachment = crate::compositor::attachment(color.resource(), &color, false);
    attachment.load = AttachmentLoad::ClearColor(wgpu::Color::BLACK);
    pass.color = Some(attachment);
    pass.depth = Some(crate::compositor::attachment(
        depth.resource(),
        &depth,
        true,
    ));
    frame.bind_water_inputs(
        &renderer.gpu.water_inputs,
        renderer.gpu.pass_counters.water.clone(),
    );
    let uniform = frame
        .prepare_uniform(crate::frame::FrameUniform::new(view, Some(&renderer.effects)).unwrap())
        .unwrap();
    frame
        .encode_frame(
            context.device(),
            encoder,
            PassPlan {
                passes: &[pass],
                views: &[color, depth],
            },
            None,
            &mut [],
            FrameInput {
                uniform,
                shadow: Some(shadow),
            },
        )
        .unwrap();
}
