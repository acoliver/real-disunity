use super::*;
use crate::compositor::{ColorDepth, FrameRenderer, PrefixScene};
use crate::draw::PreparedScene;
use crate::offscreen::LinearRgbaImage;
use worldrunner_render_post::{AttachmentView, FrameConfig, Readback, ResourceRef, ToneMap};

mod emission;
mod msaa_overflow;
mod procedural;
mod surface_readback;

#[test]
fn decal_refuses_mesh_blend_but_accepts_opaque_and_mask() {
    let projected = |mode| {
        let surface = Surface {
            mode,
            ..opaque(WHITE, 0)
        };
        fixture(&[surface], true)
            .with_decals(vec![worldrunner_render_plan::SceneDecal {
                material: MaterialHandle::from_raw(0),
                ..crate::draw::tests::decals::decal()
            }])
            .unwrap()
    };
    PreparedScene::new(&projected(SceneAlphaMode::Opaque)).unwrap();
    PreparedScene::new(&projected(SceneAlphaMode::Mask {
        cutoff_micro: 500_000,
    }))
    .unwrap();
    let blended = projected(SceneAlphaMode::Blend(SceneBlend::new(
        SceneBlendKind::Straight,
    )));
    assert!(matches!(
        PreparedScene::new(&blended),
        Err(DrawError::Frame(
            crate::frame::FrameError::UnsupportedEffect("unsupported decal material effect")
        ))
    ));
}

fn render_linear(context: &GpuContext, scene: &RenderScene, samples: u32) -> FrameRenderer {
    let mut renderer = FrameRenderer::hdr(
        context,
        [TARGET; 2],
        COLOR_FORMAT,
        samples,
        ToneMap::Reinhard,
        scene.effects(),
    )
    .unwrap();
    renderer.set_clear_color(wgpu::Color::TRANSPARENT).unwrap();
    let pipelines = ScenePipelines::new(
        context.device(),
        ScenePipelineOptions {
            ssao: scene.effects().unwrap().ssao().is_some(),
            ..ScenePipelineOptions::new(SCENE_FORMAT, samples)
        },
    )
    .unwrap();
    encode_linear(context, scene, &mut renderer, &pipelines);
    renderer
}

fn encode_linear(
    context: &GpuContext,
    scene: &RenderScene,
    renderer: &mut FrameRenderer,
    pipelines: &ScenePipelines,
) {
    let mut gpu = upload_scene(context.device(), context.submission(), scene, pipelines).unwrap();
    encode_retained(context, scene, renderer, pipelines, &mut gpu);
}

pub(super) fn encode_retained(
    context: &GpuContext,
    scene: &RenderScene,
    renderer: &mut FrameRenderer,
    pipelines: &ScenePipelines,
    gpu: &mut crate::draw::SceneGpu,
) {
    let mut encoder = context.submission().begin(context.device()).unwrap();
    encode_retained_frame(context, &mut encoder, scene, renderer, pipelines, gpu);
    renderer.encode_resolve(&mut encoder);
    encoder.finish().submit().unwrap();
}

pub(super) fn encode_retained_frame(
    context: &GpuContext,
    encoder: &mut wgpu::CommandEncoder,
    scene: &RenderScene,
    renderer: &mut FrameRenderer,
    pipelines: &ScenePipelines,
    gpu: &mut crate::draw::SceneGpu,
) {
    let view = view(overhead_pose(), TARGET);
    let color = AttachmentView::new(
        ResourceRef::new("scene color"),
        renderer.targets().scene().texture(),
    )
    .unwrap();
    let depth = AttachmentView::new(
        ResourceRef::new("scene depth"),
        renderer.targets().depth().texture(),
    )
    .unwrap();
    renderer
        .encoding()
        .encode_scene(
            context.device(),
            encoder,
            PrefixScene { gpu, pipelines },
            ColorDepth {
                color: &color,
                depth: &depth,
            },
            FrameUniform::new(&view, scene.effects()).unwrap(),
        )
        .unwrap();
}

pub(super) fn read_center(context: &GpuContext, texture: &wgpu::Texture) -> [f32; 4] {
    read_linear(context, texture)[(TARGET * TARGET / 2 + TARGET / 2) as usize]
}

fn read_linear(context: &GpuContext, texture: &wgpu::Texture) -> Vec<[f32; 4]> {
    let size = [texture.width(), texture.height()];
    let bytes = Readback::new(
        context.device(),
        FrameConfig::new(size, texture.format(), 1),
        1_000_000,
    )
    .unwrap()
    .read(context.device(), context.submission(), texture)
    .unwrap();
    LinearRgbaImage::from_native(
        Viewport {
            width: size[0],
            height: size[1],
        },
        texture.format(),
        &bytes,
    )
    .unwrap()
    .pixels
}

#[test]
fn rgba_uses_texture_times_material_alpha_over_a_translucent_destination_in_single_and_multisample_frames()
 {
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = context();
    let back = Surface {
        alpha: 250_000,
        ..blend(BLUE, 0, SceneBlendKind::Straight)
    };
    let a = 0.5 * 128.0 / 255.0;
    for samples in [1, 4] {
        for kind in [
            SceneBlendKind::Straight,
            SceneBlendKind::Premultiplied,
            SceneBlendKind::Additive,
        ] {
            let front = blend([255, 0, 0, 128], 1_000, kind);
            let renderer = render_linear(&context, &fixture(&[back, front], false), samples);
            let actual = read_center(&context, renderer.targets().texture());
            let expected = if kind == SceneBlendKind::Additive {
                [a, 0.0, 0.25, 0.25]
            } else {
                [a, 0.0, 0.25 * (1.0 - a), a + 0.25 * (1.0 - a)]
            };
            for (got, want) in actual.into_iter().zip(expected) {
                assert!(
                    (got - want).abs() < 0.002,
                    "{samples}x {kind:?}: {actual:?} != {expected:?}"
                );
            }
        }
    }
}

#[test]
fn additive_fog_attenuates_light_without_adding_fog_colour_per_layer() {
    use worldrunner_render_plan::{
        SceneAtmosphere, SceneBackgroundDepthPolicy, SceneCelestialComposition, SceneFogDensity,
        SceneFogDensityPolicy, SceneHeightFog,
    };
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = context();
    let fog = SceneHeightFog {
        density_policy: SceneFogDensityPolicy::BeyondStart,
        density: SceneFogDensity::new(0.15).unwrap(),
        falloff_micro_per_meter: 0,
        base_height_millimeters: 0,
        start_distance_millimeters: 0,
        radiance_micro: [0, 1_000_000, 0],
    };
    let fogged = |surfaces: &[Surface]| {
        let base = fixture(surfaces, false);
        RenderScene::new(SceneParts {
            resources: base.resources().clone(),
            geometry: base.geometry().clone(),
            terrain: None,
            effects: Some(
                base.effects()
                    .unwrap()
                    .clone()
                    .with_atmosphere(SceneAtmosphere {
                        fog: Some(fog),
                        celestial_composition: SceneCelestialComposition::Inherit,
                        celestial_exposure_micro: None,
                        background_depth_policy: SceneBackgroundDepthPolicy::ConstantDistance,
                        scattering: None,
                        horizon_radiance_micro: [0; 3],
                        zenith_radiance_micro: [0; 3],
                        gradient_exponent_micro: 1_000_000,
                        sun_angular_radius_millidegrees: 0,
                        discs: Vec::new(),
                        meshes: Vec::new(),
                        background_distance_millimeters: 20_000,
                    })
                    .unwrap(),
            ),
        })
        .unwrap()
    };
    let layer = blend(RED, 1_000, SceneBlendKind::Additive);
    let read = |scene: &RenderScene| {
        let renderer = render_linear(&context, scene, 1);
        read_center(&context, renderer.targets().texture())
    };
    let baseline = read(&fogged(&[opaque([0, 0, 0, 255], 0)]));
    let fogged_layers = read(&fogged(&[opaque([0, 0, 0, 255], 0), layer, layer]));
    let unfogged = read(&fixture(&[layer, layer], false));
    let transmitted_red = fogged_layers[0] - baseline[0];
    assert!(
        transmitted_red > 0.01 && transmitted_red < unfogged[0] - 0.01,
        "{fogged_layers:?} {baseline:?} {unfogged:?}"
    );
    assert!(
        (fogged_layers[1] - baseline[1]).abs() < 0.002,
        "{fogged_layers:?} {baseline:?}"
    );
}

#[test]
fn skinned_blend_renders_alongside_a_velocity_pipeline() {
    use crate::draw::tests::skinning::{ribbon, shifted, skeleton};
    use worldrunner_render_plan::{SceneAffineMatrix, SceneSkinPose, SkinPoseHandle};
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = context();
    let base = fixture(
        &[opaque(BLUE, 0), blend(RED, 1000, SceneBlendKind::Straight)],
        false,
    );
    let blend = SceneObject::new(
        *base.geometry().objects()[1].transform(),
        MeshHandle::from_raw(1),
        MaterialHandle::from_raw(1),
    )
    .with_skin_pose(SkinPoseHandle::from_raw(0));
    let posed = vec![SceneAffineMatrix::IDENTITY, shifted(400)];
    let scene = RenderScene::new(SceneParts {
        resources: base.resources().clone(),
        geometry: SceneGeometry::new_with_skinning_resources(
            vec![quad(), ribbon()],
            vec![base.geometry().objects()[0], blend],
            vec![skeleton(2)],
            vec![SceneSkinPose::new(posed.clone(), posed).unwrap()],
        )
        .unwrap(),
        terrain: None,
        effects: Some(
            SceneEffects::new(SceneEffectsParts {
                anti_alias: SceneAntiAlias::taa(900_000),
                ..effect_parts()
            })
            .unwrap(),
        ),
    })
    .unwrap();
    let opaque = RenderScene::new(SceneParts {
        resources: scene.resources().clone(),
        geometry: SceneGeometry::new(vec![quad()], vec![scene.geometry().objects()[0]]).unwrap(),
        terrain: None,
        effects: scene.effects().cloned(),
    })
    .unwrap();
    let a = moving_opaque_velocity(&context, &scene, true);
    let b = moving_opaque_velocity(&context, &opaque, false);
    assert!(b.iter().any(|v| v[0].abs() > 0.01));
    assert_eq!(a, b, "blended draw changed opaque motion vectors");
}

fn moving_opaque_velocity(
    context: &GpuContext,
    scene: &RenderScene,
    expect_blend: bool,
) -> Vec<[f32; 2]> {
    let mut renderer = FrameRenderer::hdr(
        context,
        [TARGET; 2],
        COLOR_FORMAT,
        1,
        ToneMap::Reinhard,
        scene.effects(),
    )
    .unwrap();
    let pipelines = ScenePipelines::new(
        context.device(),
        ScenePipelineOptions {
            taa_velocity: true,
            ..ScenePipelineOptions::new(SCENE_FORMAT, 1)
        },
    )
    .unwrap();
    let mut gpu = upload_scene(context.device(), context.submission(), scene, &pipelines).unwrap();
    let handle = gpu.instance_handles().next().unwrap();
    encode_retained(context, scene, &mut renderer, &pipelines, &mut gpu);
    gpu.set_instance_transform(
        handle,
        SceneTransform::from_uniform_scale([200, 0, 0], MICRO),
    )
    .unwrap();
    encode_retained(context, scene, &mut renderer, &pipelines, &mut gpu);
    if expect_blend {
        let pixels = read_linear(context, renderer.targets().texture());
        assert!(pixels.iter().any(|p| p[0] > 0.4 && p[2] > 0.4));
    }
    crate::draw::tests::velocity::read_velocity(
        context,
        renderer.targets().velocity_texture().unwrap(),
    )
}

#[test]
fn noncasting_pane_does_not_change_caster_fit_or_retain_a_caster_edit() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = context();
    let pipelines =
        ScenePipelines::new(context.device(), ScenePipelineOptions::new(SCENE_FORMAT, 1)).unwrap();
    for cast_shadows in [false, true] {
        let pane = Surface {
            mode: SceneAlphaMode::Blend(SceneBlend {
                cast_shadows,
                ..SceneBlend::new(SceneBlendKind::Straight)
            }),
            ..blend(RED, -1000, SceneBlendKind::Straight)
        };
        let scene = fixture(&[pane], false);
        let mut gpu =
            upload_scene(context.device(), context.submission(), &scene, &pipelines).unwrap();
        let mut fit = glam::Mat4::IDENTITY;
        gpu.caster_matrices(std::slice::from_mut(&mut fit));
        assert_eq!(fit != glam::Mat4::IDENTITY, cast_shadows);
        let handle = gpu.instance_handles().next().unwrap();
        let seen = gpu.caster_sequence();
        gpu.set_instance_transform(
            handle,
            SceneTransform::from_uniform_scale([0, 0, -500], MICRO),
        )
        .unwrap();
        assert_eq!(gpu.caster_sequence() != seen, cast_shadows);
    }
}

#[test]
fn opted_in_pane_writes_depth_without_entering_the_prepass() {
    use worldrunner_render_plan::SceneSsr;
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = context();
    let depth = |depth_write| {
        let pane = Surface {
            mode: SceneAlphaMode::Blend(SceneBlend {
                depth_write,
                ..SceneBlend::new(SceneBlendKind::Straight)
            }),
            ..blend(RED, 1000, SceneBlendKind::Straight)
        };
        let base = fixture(&[opaque(BLUE, 0), pane], false);
        let scene = with_effects(
            &base,
            base.effects()
                .unwrap()
                .clone()
                .with_ssr(SceneSsr {
                    enabled: true,
                    ..Default::default()
                })
                .unwrap(),
        );
        let renderer = render_linear(&context, &scene, 1);
        let read = |texture: &wgpu::Texture| {
            Readback::new(
                context.device(),
                FrameConfig::new([TARGET; 2], texture.format(), 1),
                1_000_000,
            )
            .unwrap()
            .read(context.device(), context.submission(), texture)
            .unwrap()
        };
        let final_depth = read(renderer.post_water_depth().unwrap().texture());
        let metadata = renderer.ssao.as_ref().unwrap();
        let before_alpha = renderer.snapshots.as_ref().unwrap()[0]
            .before_alpha
            .as_ref()
            .unwrap();
        let offset = ((TARGET * TARGET / 2 + TARGET / 2) * 4) as usize;
        (
            f32::from_le_bytes(final_depth[offset..offset + 4].try_into().unwrap()),
            read(metadata.passes.depth_levels()[0]),
            read(&metadata.normals),
            read(before_alpha),
        )
    };
    let (without, prepass, normals, before) = depth(false);
    let (with, depth_write, normals_write, before_write) = depth(true);
    assert_eq!(prepass, depth_write, "prepass depth");
    assert_eq!(normals, normals_write, "prepass normals");
    assert_eq!(before, before_write, "pre-alpha reflection depth");
    assert!(
        with.is_finite() && with > 0.0 && with < without - 0.5,
        "{with} vs {without}"
    );
}

pub(super) fn with_effects(base: &RenderScene, effects: SceneEffects) -> RenderScene {
    RenderScene::new(SceneParts {
        resources: base.resources().clone(),
        geometry: base.geometry().clone(),
        terrain: None,
        effects: Some(effects),
    })
    .unwrap()
}

#[test]
fn pane_ambient_light_does_not_use_the_wall_occlusion() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = context();
    let scene = |ao: bool, pane: bool| {
        let wall = Surface {
            scale: 4_000_000,
            ..opaque(WHITE, 0)
        };
        let crest = Surface {
            mesh: 2,
            ..opaque(WHITE, 300)
        };
        let front = Surface {
            alpha: 1_000_000,
            scale: 3_000_000,
            ..blend(BLUE, 1400, SceneBlendKind::Straight)
        };
        let mut surfaces = vec![wall, crest];
        if pane {
            surfaces.push(front);
        }
        let base = fixture(&surfaces, true);
        let mut effects = effect_parts();
        effects.sun.irradiance_micro = 0;
        effects.ambient = SceneAmbient {
            sky_irradiance_micro: 1_000_000,
            ground_irradiance_micro: 1_000_000,
        };
        effects.ssao = ao.then(|| crate::draw::tests::ssao::settings(2_000_000));
        with_effects(&base, SceneEffects::new(effects).unwrap())
    };
    let render = |ao, pane| {
        let renderer = render_linear(&context, &scene(ao, pane), 1);
        read_linear(&context, renderer.targets().texture())
    };
    let bare = render(false, false);
    let shaded = render(true, false);
    let pane = render(false, true);
    let pane_with_ao = render(true, true);
    let mut count = 0;
    for (((bare, shaded), pane), with_ao) in bare.iter().zip(&shaded).zip(&pane).zip(&pane_with_ao)
    {
        if bare[0] - shaded[0] > 0.03 && pane[2] > 0.9 && pane[0] < 0.002 {
            count += 1;
            assert!(
                (pane[2] - with_ao[2]).abs() < 0.002,
                "{pane:?} vs {with_ao:?}"
            );
        }
    }
    println!("pane samples over measurably occluded opaque geometry: {count}");
    assert!(
        count > 10,
        "fixture did not place the pane over the occlusion"
    );
}

#[test]
fn additive_overflow_is_a_saturated_source_for_hdr_bloom() {
    use worldrunner_render_plan::{
        SceneLocalLight, SceneLocalLightKind, SceneLocalLightParts, SceneLocalLights, SceneTint,
    };
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = context();
    let layer = Surface {
        alpha: 1_000_000,
        ..blend(RED, 1000, SceneBlendKind::Additive)
    };
    let lamp = SceneLocalLight::new(SceneLocalLightParts {
        position_millimeters: [0, -10, 1010],
        range_millimeters: 2000,
        decay_micro: 2_000_000,
        color: SceneTint::new([1_000_000, 0, 0]).unwrap(),
        specular_scale_micro: 0,
        layer_mask: u32::MAX,
        kind: SceneLocalLightKind::Point,
        intensity_micro: 20_000_000,
    })
    .unwrap();
    let read = |layers: &[Surface]| {
        let base = fixture(layers, true);
        let effects = bloom_effects(&base);
        let scene = with_effects(&base, effects)
            .with_local_lights(SceneLocalLights::new(vec![lamp; 256]).unwrap())
            .unwrap();
        let renderer = render_linear(&context, &scene, 1);
        let raw = read_linear(&context, renderer.targets().texture());
        (raw, read_hdr_output(&context, &renderer))
    };
    let (once, _) = read(&[layer]);
    let (twice, output) = read(&[layer, layer]);
    assert_additive_sum(&once, &twice);
    assert!(
        twice
            .iter()
            .zip(output.pixels.chunks_exact(4))
            .any(|(raw, display)| { raw[0] == 0.0 && display[0] > 30 }),
        "overflowing light did not survive the bloom prefilter"
    );
    assert_isolated_overflow_bloom(&context, &fixture(&[layer], true));
}

fn bloom_effects(base: &RenderScene) -> SceneEffects {
    use worldrunner_render_plan::{SceneBloom, SceneHdrPost};
    base.effects()
        .unwrap()
        .clone()
        .with_hdr_post(SceneHdrPost {
            tone_map: None,
            grading: None,
            adaptive_exposure: None,
            bloom: Some(SceneBloom {
                threshold_micro: 1_000_000,
                soft_knee_micro: 0,
                intensity_micro: 1_000_000,
                levels: 4,
                recipe: None,
            }),
            fxaa_subpixel_micro: None,
            fxaa_quality: None,
        })
        .unwrap()
}

fn read_hdr_output(context: &GpuContext, renderer: &FrameRenderer) -> crate::offscreen::RgbaImage {
    let mut target = crate::offscreen::OffscreenTarget::new(
        context.device(),
        Viewport {
            width: TARGET,
            height: TARGET,
        },
    )
    .unwrap();
    let mut encoder = context.submission().begin(context.device()).unwrap();
    renderer
        .encode_output(&mut encoder, target.color_view())
        .unwrap();
    target.encode_readback(&mut encoder).unwrap();
    let submission = encoder.finish().submit().unwrap();
    target
        .read_encoded(context, submission.index().unwrap())
        .unwrap()
}

fn assert_isolated_overflow_bloom(context: &GpuContext, base: &RenderScene) {
    let effects = bloom_effects(base);
    let renderer = FrameRenderer::hdr(
        context,
        [TARGET; 2],
        COLOR_FORMAT,
        1,
        ToneMap::Reinhard,
        Some(&effects),
    )
    .unwrap();
    let read = |red: f32| {
        paint_bloom_patch(context, &renderer, red);
        let raw = read_linear(context, renderer.targets().texture());
        assert_eq!(
            raw[(TARGET * (TARGET / 2) + TARGET / 2) as usize][0].to_bits(),
            red.to_bits()
        );
        (raw, read_hdr_output(context, &renderer))
    };
    let (raw, overflow) = read(f32::INFINITY);
    let (_, saturated) = read(65_504.0);
    let (_, zero) = read(0.0);
    let mut halo = 0;
    for (index, _) in raw.iter().enumerate().filter(|(_, p)| p[0] == 0.0) {
        let at = 4 * index;
        assert_eq!(overflow.pixels[at], saturated.pixels[at]);
        assert_eq!(zero.pixels[at], 0);
        halo += usize::from(overflow.pixels[at] > 30);
    }
    assert!(
        halo > 10,
        "isolated overflow generated only {halo} bright halo pixels"
    );
}

fn paint_bloom_patch(context: &GpuContext, renderer: &FrameRenderer, red: f32) {
    use worldrunner_render_post::{FullscreenDescriptor, fullscreen_pass, fullscreen_pipeline};
    let device = context.device();
    let source = format!(
        r"
        @vertex fn vs(@builtin(vertex_index) i: u32) -> @builtin(position) vec4<f32> {{
            let corner = vec2<f32>(f32((i << 1u) & 2u), f32(i & 2u));
            return vec4<f32>(2.0 * corner - 1.0, 0.0, 1.0);
        }}
        @fragment fn fs(@builtin(position) p: vec4<f32>) -> @location(0) vec4<f32> {{
            let hot_texel = all(abs(p.xy - vec2<f32>({center}.0)) < vec2<f32>(2.0));
            return vec4<f32>(select(0.0, bitcast<f32>({bits}u), hot_texel), 0.0, 0.0, 1.0);
        }}",
        center = TARGET / 2,
        bits = red.to_bits()
    );
    let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: Some("isolated bloom patch"),
        source: wgpu::ShaderSource::Wgsl(source.into()),
    });
    let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor::default());
    let pipeline = fullscreen_pipeline(
        device,
        FullscreenDescriptor {
            label: None,
            layout: &layout,
            module: &module,
            vertex_entry: "vs",
            fragment_entry: "fs",
            format: SCENE_FORMAT,
            constants: &[],
        },
    );
    let mut encoder = context.submission().begin(device).unwrap();
    fullscreen_pass(
        &mut encoder,
        None,
        wgpu::RenderPassColorAttachment {
            view: renderer.targets().resolved(),
            resolve_target: None,
            depth_slice: None,
            ops: wgpu::Operations {
                load: wgpu::LoadOp::Clear(wgpu::Color::BLACK),
                store: wgpu::StoreOp::Store,
            },
        },
        &pipeline,
        &[],
    );
    encoder.finish().submit().unwrap();
}

fn assert_additive_sum(once: &[[f32; 4]], twice: &[[f32; 4]]) {
    const HALF_MAX: f32 = 65_504.0;
    let peak = |pixels: &[[f32; 4]]| pixels.iter().map(|p| p[0]).max_by(f32::total_cmp).unwrap();
    let infinite = twice.iter().filter(|p| p[0] == f32::INFINITY).count();
    let saturated = twice
        .iter()
        .filter(|p| p[0].to_bits() == HALF_MAX.to_bits())
        .count();
    println!(
        "stored additive red: one layer peak={}; two layer peak={}, saturated={saturated}, +inf={infinite}",
        peak(once),
        peak(twice)
    );
    assert_eq!(peak(once).to_bits(), HALF_MAX.to_bits());
    let mut doubled = 0;
    for (single, pair) in once.iter().zip(twice) {
        let sum = 2.0 * single[0];
        // Two half-float stores may each round by one float16 step.
        let expected = sum.min(HALF_MAX);
        let tolerance = expected.max(2.0_f32.powi(-14)) * (2.0 / 1024.0);
        if sum > HALF_MAX && pair[0] == f32::INFINITY {
            continue;
        }
        assert!(
            (pair[0] - expected).abs() <= tolerance,
            "{single:?} + {single:?} -> {pair:?}"
        );
        if (1.0..HALF_MAX).contains(&sum) {
            doubled += 1;
        }
    }
    assert!(
        doubled > 10,
        "fixture did not measure both layers below saturation"
    );
}

#[test]
fn stock_mesh_alpha_metadata_ignores_a_smaller_auxiliary_opaque_first() {
    check_auxiliary_metadata_routing(true);
}

#[test]
fn without_stock_mesh_alpha_metadata_checks_the_first_authored_opaque_extent() {
    check_auxiliary_metadata_routing(false);
}

fn check_auxiliary_metadata_routing(mesh_alpha: bool) {
    use crate::draw::tests::ssr_acceptance::blend::{auxiliary_opaque, encode_auxiliary_frame};
    use worldrunner_render_post::{AttachmentLoad, FrameError};

    let _session = crate::test_support::SceneTestSession::acquire();
    let context = context();
    let device = context.device();
    let surfaces = [opaque(BLUE, 0), blend(RED, 1000, SceneBlendKind::Straight)];
    let mut effects = effect_parts();
    effects.ssao = Some(crate::draw::tests::ssao::settings(1_000_000));
    let scene = fixture_with_effects(&surfaces[..if mesh_alpha { 2 } else { 1 }], false, effects);
    let mut renderer = FrameRenderer::hdr(
        &context,
        [TARGET; 2],
        COLOR_FORMAT,
        1,
        ToneMap::Reinhard,
        scene.effects(),
    )
    .unwrap();
    let pipelines = ScenePipelines::new(
        device,
        ScenePipelineOptions {
            ssao: true,
            ..ScenePipelineOptions::new(SCENE_FORMAT, 1)
        },
    )
    .unwrap();
    let mut gpu = upload_scene(device, context.submission(), &scene, &pipelines).unwrap();
    let mut views = Vec::new();
    let (mut auxiliary, declaration) = auxiliary_opaque(device, [TARGET / 2; 2], &mut views);
    auxiliary.color.as_mut().unwrap().load = AttachmentLoad::ClearColor(wgpu::Color::GREEN);
    let result = encode_auxiliary_frame(
        &context,
        &mut renderer,
        PrefixScene {
            gpu: &mut gpu,
            pipelines: &pipelines,
        },
        &FrameUniform::new(&view(overhead_pose(), TARGET), scene.effects()).unwrap(),
        (&auxiliary, &declaration, &views),
        true,
    );
    if mesh_alpha {
        result.unwrap();
        let stock = read_center(&context, renderer.targets().texture());
        assert_eq!(
            stock.map(f32::to_bits),
            [0.5, 0.0, 0.5, 1.0].map(f32::to_bits)
        );
        let green = [0.0, 1.0, 0.0, 1.0].map(f32::to_bits);
        assert!(
            read_linear(&context, views[0].texture())
                .iter()
                .all(|pixel| pixel.map(f32::to_bits) == green)
        );
        let normals = &renderer.ssao.as_ref().unwrap().normals;
        assert_eq!(
            read_center(&context, normals)[3].to_bits(),
            1.0_f32.to_bits(),
            "stock prepass coverage"
        );
        println!("stock center: {stock:?}; smaller auxiliary remained green");
    } else {
        assert_eq!(
            result,
            Err(FrameError::SsaoSettings(
                "prepass and opaque render extents must match"
            ))
        );
    }
}
