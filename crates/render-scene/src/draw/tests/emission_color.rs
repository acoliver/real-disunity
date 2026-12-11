use super::*;
use worldrunner_render_plan::{
    SceneEmissionColor, SceneImpostor, SceneImpostorChannels, SceneImpostorLayout,
    SceneMaterialChannels, SceneSpecularConvention, TexelFormat, TextureChannel,
};

const ORANGE: [u32; 3] = [2_500_000, 625_000, 0];
const HDR_ORANGE: [f32; 3] = [2.5, 0.625, 0.0];

fn texels(width: u32, bytes: Box<[u8]>) -> SceneTexture {
    SceneTexture::Texels {
        format: TexelFormat::Rgba8Unorm,
        color_space: TextureColorSpace::Linear,
        width,
        height: 1,
        mips: 1,
        bytes,
    }
}

fn fixture(billboard: bool, mapped: bool, cutout: bool) -> RenderScene {
    let albedo = if cutout {
        let texels = [[16, 12, 20, 0]; 2]
            .into_iter()
            .chain([[16, 12, 20, 255]; 6]);
        texels.flatten().collect::<Vec<_>>()
    } else {
        vec![16, 12, 20, 255]
    };
    let mut textures = vec![texels(if cutout { 8 } else { 1 }, albedo.into())];
    if mapped {
        let mask = [[0, 255, 0, 255]; 4]
            .into_iter()
            .chain([[255, 0, 0, 255]; 4]);
        textures.push(texels(8, mask.flatten().collect::<Vec<_>>().into()));
    }
    let material = SceneMaterial::new(SceneMaterialParts {
        alpha_mode: if cutout {
            SceneAlphaMode::Mask {
                cutoff_micro: 500_000,
            }
        } else {
            SceneAlphaMode::Opaque
        },
        ..emission_parts(mapped.then(|| TextureHandle::from_raw(1)))
    })
    .unwrap()
    .with_channels(SceneMaterialChannels {
        self_illumination: if mapped {
            TextureChannel::G
        } else {
            TextureChannel::R
        },
        ..SceneMaterialChannels::default()
    })
    .unwrap()
    .with_emission_color(SceneEmissionColor::new(ORANGE).unwrap());
    emission_scene(billboard, textures, &material, !cutout)
}

fn emission_material(mask: Option<TextureHandle>) -> SceneMaterial {
    SceneMaterial::new(emission_parts(mask)).unwrap()
}

fn emission_parts(mask: Option<TextureHandle>) -> SceneMaterialParts {
    SceneMaterialParts {
        albedo: TextureHandle::from_raw(0),
        normal: None,
        roughness_metallic: None,
        ambient_occlusion: None,
        self_illumination: mask,
        roughness_micro: 500_000,
        metalness_micro: 0,
        alpha_mode: SceneAlphaMode::Opaque,
        double_sided: true,
    }
}

fn card_atlas() -> SceneImpostor {
    SceneImpostor::new(SceneImpostorLayout::AzimuthElevation, [1, 1], 0, false).unwrap()
}

fn emission_scene(
    billboard: bool,
    textures: Vec<SceneTexture>,
    material: &SceneMaterial,
    ssr: bool,
) -> RenderScene {
    let material = if billboard && material.impostor().is_none() {
        material.with_impostor(card_atlas())
    } else {
        *material
    };
    let mesh = if billboard {
        card(Some(BillboardPolicy::YawLocked))
    } else {
        quad()
    };
    let effects = SceneEffects::new(effect_parts()).unwrap();
    let effects = if ssr {
        effects.with_ssr(request()).unwrap()
    } else {
        effects
    };
    RenderScene::new(SceneParts {
        resources: SceneResources::new(textures, vec![material]).unwrap(),
        geometry: SceneGeometry::new(
            vec![mesh],
            vec![SceneObject::new(
                identity(),
                MeshHandle::from_raw(0),
                MaterialHandle::from_raw(0),
            )],
        )
        .unwrap(),
        terrain: None,
        effects: Some(effects),
    })
    .unwrap()
}

fn face_on_frame(source: &RenderScene, billboard: bool) -> FrameUniform {
    let (eye, target, up) = if billboard {
        ([0, -4000, 1000], [0, 0, 1000], [0.0, 0.0, 1.0])
    } else {
        ([0, 0, 4000], [0, 0, 0], [0.0, 1.0, 0.0])
    };
    let view = SceneView::orthographic(
        CameraPose {
            eye_millimeters: eye,
            target_millimeters: target,
        },
        crate::OrthographicLens {
            vertical_half_extent_meters: 2.0,
            near_meters: 0.1,
            far_meters: 10.0,
        },
        up,
        Viewport {
            width: 32,
            height: 32,
        },
    )
    .unwrap();
    without_lighting(FrameUniform::new(&view, source.effects()).unwrap())
}

struct Pixels {
    rgb: [Vec<f32>; 3],
    depth: Vec<f32>,
}

impl Pixels {
    fn read(context: &GpuContext, renderer: &FrameRenderer) -> Self {
        let target = renderer.targets().scene().texture();
        Self {
            rgb: [0, 1, 2].map(|lane| channel(context, target, 0, lane)),
            depth: channel(context, renderer.targets().depth().texture(), 0, 0),
        }
    }

    fn check_columns(&self, xs: std::ops::Range<usize>, expected: [f32; 3], covered: bool) {
        // The two-metre surface fills [8, 24) on both axes in the four-metre view.
        for y in 8..24 {
            for x in xs.clone() {
                let i = 32 * y + x;
                if covered {
                    assert!(self.depth[i] < 1.0, "missing coverage at ({x}, {y})");
                } else {
                    assert_eq!(
                        self.depth[i].to_bits(),
                        1.0_f32.to_bits(),
                        "discarded sample wrote depth at ({x}, {y})"
                    );
                }
                assert_rgb(i, self.rgb.each_ref().map(|lane| lane[i]), expected);
            }
        }
    }
}

fn check_hdr(billboard: bool, mapped: bool) {
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = context();
    let source = fixture(billboard, mapped, false);
    let maps = prepare_test_environment(&context, SceneSpecularConvention::default(), &[0; 6 * 8]);
    let renderer = render_with_environment(
        &context,
        &source,
        1,
        &maps,
        &face_on_frame(&source, billboard),
    );
    let pixels = Pixels::read(&context, &renderer);
    if mapped {
        // Green is full on the left and zero on the right. Red is the inverse.
        pixels.check_columns(9..15, HDR_ORANGE, true);
        pixels.check_columns(17..23, [0.0; 3], true);
    } else {
        pixels.check_columns(8..24, HDR_ORANGE, true);
    }
}

fn check_forward_cutout(billboard: bool) {
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = context();
    let source = fixture(billboard, true, true);
    let mut frame = face_on_frame(&source, billboard);
    // This standalone draw owns exposure in the shader, unlike the compositor's post path.
    frame.exposure = 1.5;
    let pipelines = ScenePipelines::new(
        context.device(),
        ScenePipelineOptions::new(TextureFormat::Rgba16Float, 1),
    )
    .unwrap();
    let renderer = draw_forward(&context, &source, &frame, &pipelines);
    let pixels = Pixels::read(&context, &renderer);
    // The first two albedo texels are transparent, inside the bright side of the emission map.
    pixels.check_columns(9..11, [0.0; 3], false);
    pixels.check_columns(13..15, [3.75, 0.9375, 0.0], true);
    pixels.check_columns(17..23, [0.0; 3], true);
}

fn draw_forward(
    context: &GpuContext,
    source: &RenderScene,
    frame: &FrameUniform,
    pipelines: &ScenePipelines,
) -> FrameRenderer {
    let renderer = FrameRenderer::hdr(
        context,
        [32, 32],
        COLOR_FORMAT,
        1,
        ToneMap::Reinhard,
        source.effects(),
    )
    .unwrap();
    assert!(renderer.ssr.is_none());
    let gpu = upload_scene(context.device(), context.submission(), source, pipelines).unwrap();
    gpu.set_frame(context.submission(), *frame);
    let color = renderer
        .targets()
        .scene()
        .texture()
        .create_view(&TextureViewDescriptor::default());
    let depth = renderer
        .targets()
        .depth()
        .texture()
        .create_view(&TextureViewDescriptor::default());
    let mut encoder = context.submission().begin(context.device()).unwrap();
    record_scene(&mut encoder, &color, &depth, &gpu, pipelines).unwrap();
    encoder.finish().submit().unwrap().index().unwrap();
    renderer
}

#[test]
fn forward_mesh_cutout_applies_exposure_to_emission_color() {
    check_forward_cutout(false);
}

#[test]
fn forward_card_cutout_applies_exposure_to_emission_color() {
    check_forward_cutout(true);
}

#[test]
fn mapped_emission_color_reaches_the_hdr_forward_target() {
    check_hdr(false, true);
}

#[test]
fn mapped_emission_color_reaches_the_hdr_card_target() {
    check_hdr(true, true);
}

#[test]
fn constant_emission_color_needs_no_texture() {
    check_hdr(false, false);
}

#[test]
fn explicit_emission_above_four_reaches_the_hdr_target_unclamped() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = context();
    let base = fixture(false, false, false);
    let material = base.resources().materials()[0]
        .with_emission_color(SceneEmissionColor::new([9_500_000, 0, 0]).unwrap());
    let source = base
        .with_resources(
            SceneResources::new(base.resources().textures().to_vec(), vec![material]).unwrap(),
            base.geometry().clone(),
            base.effects().cloned(),
        )
        .unwrap();
    let maps = prepare_test_environment(&context, SceneSpecularConvention::default(), &[0; 6 * 8]);
    let renderer =
        render_with_environment(&context, &source, 1, &maps, &face_on_frame(&source, false));
    let pixels = Pixels::read(&context, &renderer);
    pixels.check_columns(8..24, [9.5, 0.0, 0.0], true);
}

fn dark_frame(source: &RenderScene, billboard: bool) -> FrameUniform {
    let frame = if billboard {
        frame_from(CameraPose {
            eye_millimeters: [0, -4000, 2000],
            target_millimeters: [0, 0, 1000],
        })
    } else {
        frame(source)
    };
    without_lighting(frame)
}

fn without_lighting(mut frame: FrameUniform) -> FrameUniform {
    frame.sun_irradiance = glam::Vec3::ZERO;
    frame.ambient_sky = glam::Vec3::ZERO;
    frame.ambient_ground = glam::Vec3::ZERO;
    frame
}

fn check_covered_rgb(context: &GpuContext, renderer: &FrameRenderer, expected: [f32; 3]) {
    let target = renderer.targets().scene().texture();
    let rgb = [0, 1, 2].map(|lane| channel(context, target, 0, lane));
    let depth = channel(context, renderer.targets().depth().texture(), 0, 0);
    let mut checked = 0;
    for (i, _) in depth.iter().enumerate().filter(|(_, d)| **d < 1.0) {
        let actual = rgb.each_ref().map(|lane| lane[i]);
        assert_rgb(i, actual, expected);
        checked += 1;
    }
    assert!(checked > 8);
}

fn assert_rgb(i: usize, actual: [f32; 3], expected: [f32; 3]) {
    assert!(
        actual
            .into_iter()
            .zip(expected)
            .all(|(a, e)| (a - e).abs() < 0.002),
        "pixel {i}: expected {expected:?}, got {actual:?}"
    );
}

fn packed_impostor_material(standalone_mask: Option<TextureHandle>) -> SceneMaterial {
    let atlas = card_atlas()
        .with_channels(SceneImpostorChannels::RoughTranslucencyEmissionOcclusion)
        .with_material_channels(SceneMaterialChannels {
            self_illumination: TextureChannel::B,
            ..SceneMaterialChannels::PACKED_IMPOSTOR
        })
        .unwrap();
    SceneMaterial::new(SceneMaterialParts {
        roughness_metallic: Some(TextureHandle::from_raw(1)),
        ambient_occlusion: Some(TextureHandle::from_raw(2)),
        ..emission_parts(standalone_mask)
    })
    .unwrap()
    .with_impostor(atlas)
    .with_emission_color(SceneEmissionColor::new(ORANGE).unwrap())
}

fn check_packed_impostor(material: &SceneMaterial, textures: Vec<SceneTexture>) {
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = context();
    let source = emission_scene(true, textures, material, true);
    let maps = prepare_test_environment(&context, SceneSpecularConvention::default(), &[0; 6 * 8]);
    let renderer = render_with_environment(&context, &source, 1, &maps, &dark_frame(&source, true));
    // The selected blue lane is 102/255. The other lanes would yield 0 or full strength.
    check_covered_rgb(&context, &renderer, [1.0, 0.25, 0.0]);
}

fn packed_impostor_textures() -> Vec<SceneTexture> {
    [[16, 12, 20, 255], [255, 0, 0, 255], [0, 255, 102, 255]]
        .map(|rgba| texels(1, Box::new(rgba)))
        .into()
}

#[test]
fn packed_impostor_emission_color_uses_the_authored_lane_over_the_separate_map() {
    let mut textures = packed_impostor_textures();
    textures.push(texels(1, Box::new([255, 0, 0, 255])));
    let material = packed_impostor_material(Some(TextureHandle::from_raw(3)));
    check_packed_impostor(&material, textures);
}

#[test]
fn packed_only_impostor_emission_color_uses_the_authored_lane() {
    let packed_only = packed_impostor_material(None);
    check_packed_impostor(&packed_only, packed_impostor_textures());
}

const RELIEF_DEPTH_CODE: u8 = 128;

fn relief_emission_scene(cutout: bool) -> RenderScene {
    let base = super::impostor::relief_scene();
    let material = base.resources().materials()[0]
        .with_impostor(
            SceneImpostor::new(SceneImpostorLayout::AzimuthElevation, [4, 1], 0, true)
                .unwrap()
                .with_relief(TextureHandle::from_raw(2), 3000)
                .unwrap(),
        )
        .with_emission_color(SceneEmissionColor::new(ORANGE).unwrap());
    let mut textures = base.resources().textures().to_vec();
    // All four captures have identical alpha, even when the atlas blends them.
    let cell = std::array::from_fn::<_, 8, _>(|x| {
        [
            16,
            12,
            20,
            if cutout && (2..4).contains(&x) {
                0
            } else {
                255
            },
        ]
    });
    textures[0] = texels(32, cell.as_flattened().repeat(4).into());
    textures[2] = texels(32, vec![RELIEF_DEPTH_CODE; 32 * 4].into());
    RenderScene::new(SceneParts {
        resources: SceneResources::new(textures, vec![material]).unwrap(),
        geometry: base.geometry().clone(),
        terrain: None,
        effects: None,
    })
    .unwrap()
}

#[test]
fn explicit_emission_color_reaches_relief_cards_and_mask_discards_colour_and_depth() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = context();
    let pipelines = ScenePipelines::new(
        context.device(),
        ScenePipelineOptions::new(TextureFormat::Rgba16Float, 1),
    )
    .unwrap();
    let source = relief_emission_scene(false);
    // The pose targets the card centre at Z = 1 m.
    let view = SceneView::new(
        CameraPose {
            eye_millimeters: [0, -4000, 1000],
            target_millimeters: [0, 0, 1000],
        },
        SceneCamera {
            vertical_fov_millidegrees: 90_000,
            near_plane_millimeters: 1000,
            far_plane_millimeters: 3000,
        },
        Viewport {
            width: 32,
            height: 32,
        },
    )
    .unwrap();
    // Keep the lit shading path with zero sun and ambient and no environment maps.
    let mut frame = FrameUniform::new(&view, source.effects()).unwrap();
    frame.unlit = false;
    frame.sun_direction = glam::Vec3::Z;

    let (_, displacement_mm) = source.resources().materials()[0]
        .impostor()
        .unwrap()
        .relief()
        .unwrap();
    let card_distance = -frame.view.transform_point3(glam::Vec3::Z).z;
    let displacement = f32::from(u16::try_from(displacement_mm).unwrap()) / 1000.0;
    let distance = card_distance - displacement * (f32::from(RELIEF_DEPTH_CODE) / 255.0);
    let [near, far] = view.clip_distances_meters();
    assert!(near < distance && distance < far && far < card_distance);
    let expected_depth = far / (far - near) * (1.0 - near / distance);

    let cutout = relief_emission_scene(true);
    let [full, cutout] = [&source, &cutout]
        .map(|scene| Pixels::read(&context, &draw_forward(&context, scene, &frame, &pipelines)));
    // The card spans [12, 20) on both axes. Columns 14 and 15 sample cut texels
    // 2 and 3 in each cell, and columns 16 and 17 sample opaque texels 4 and 5.
    for y in 14..18 {
        for x in 14..18 {
            let i = 32 * y + x;
            check_relief_sample(&full, i, expected_depth);
            if x < 16 {
                assert_eq!(
                    cutout.rgb.each_ref().map(|lane| lane[i].to_bits()),
                    [0; 3],
                    "discarded pixel {i} wrote colour"
                );
                assert_eq!(
                    cutout.depth[i].to_bits(),
                    1.0_f32.to_bits(),
                    "discarded pixel {i} wrote depth"
                );
            } else {
                check_relief_sample(&cutout, i, expected_depth);
            }
        }
    }
}

fn check_relief_sample(pixels: &Pixels, i: usize, expected_depth: f32) {
    assert_rgb(i, pixels.rgb.each_ref().map(|lane| lane[i]), HDR_ORANGE);
    assert!(
        (pixels.depth[i] - expected_depth).abs() < 0.00001,
        "pixel {i}: expected depth {expected_depth}, got {}",
        pixels.depth[i]
    );
}

#[test]
fn emission_color_leaves_reflection_environment_and_factor_payloads_identical() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = context();
    let maps = environment(&context);
    for billboard in [false, true] {
        check_ssr_payloads(&context, &maps, billboard);
    }
}

fn check_ssr_payloads(
    context: &GpuContext,
    maps: &crate::sky::preparation::PreparedEnvironmentMaps,
    billboard: bool,
) {
    let geometry = if billboard { "card" } else { "mesh" };
    let base = fixture(billboard, false, false);
    let material = base.resources().materials()[0];
    let scene_with_material = |material| {
        base.with_resources(
            SceneResources::new(base.resources().textures().to_vec(), vec![material]).unwrap(),
            base.geometry().clone(),
            base.effects().cloned(),
        )
        .unwrap()
    };
    let absent = scene_with_material(material.without_emission_color());
    let black =
        scene_with_material(material.with_emission_color(SceneEmissionColor::new([0; 3]).unwrap()));
    let emission = SceneEmissionColor::new([0, 0, 2_000_000]).unwrap();
    let nonzero = scene_with_material(material.with_emission_color(emission));
    let frame = if billboard {
        dark_frame(&base, true)
    } else {
        frame(&base)
    };
    let renders = [&absent, &black, &nonzero]
        .map(|source| render_with_environment(context, source, 1, maps, &frame));
    for (i, payload) in [(1, "environment specular"), (2, "reflection factor")] {
        let read = |renderer: &FrameRenderer, lane| {
            channel(
                context,
                renderer.ssr.as_ref().unwrap().textures()[i],
                0,
                lane,
            )
            .into_iter()
            .map(f32::to_bits)
            .collect::<Vec<_>>()
        };
        assert!(
            read(&renders[0], 0)
                .into_iter()
                .filter(|&bits| f32::from_bits(bits) > 0.0)
                .count()
                > 8,
            "{geometry}: {payload} attachment is not populated"
        );
        for renderer in &renders[1..] {
            for lane in 0..4 {
                assert!(
                    read(&renders[0], lane) == read(renderer, lane),
                    "{geometry}: {payload} attachment changed in lane {lane}"
                );
            }
        }
    }
    let [absent, black, nonzero] = renders
        .each_ref()
        .map(|renderer| Pixels::read(context, renderer));
    check_ssr_scene_delta(geometry, &absent, &black, &nonzero, emission);
}

fn check_ssr_scene_delta(
    geometry: &str,
    absent: &Pixels,
    black: &Pixels,
    nonzero: &Pixels,
    emission: SceneEmissionColor,
) {
    assert_eq!(
        absent.rgb, black.rgb,
        "{geometry}: black override changed scene color"
    );
    assert_eq!(absent.depth, black.depth, "{geometry}: black changed depth");
    assert_eq!(
        absent.depth, nonzero.depth,
        "{geometry}: emission changed depth"
    );
    let delta = emission
        .channels()
        .map(|micro| crate::geometry::micro_to_unit(i64::from(micro)));
    let mut covered = 0;
    for (i, &depth) in absent.depth.iter().enumerate() {
        let on_surface = depth < 1.0;
        covered += usize::from(on_surface);
        for (lane, expected) in delta.into_iter().enumerate() {
            let base = absent.rgb[lane][i];
            let emitted = nonzero.rgb[lane][i];
            if on_surface {
                // Each binary16 attachment store can truncate by up to one ULP.
                // Subtracting the two stores combines their conversion errors.
                let tolerance = half_store_ulp(base) + half_store_ulp(emitted);
                let actual = emitted - base;
                assert!(
                    (actual - expected).abs() <= tolerance,
                    "{geometry}: pixel {i}, lane {lane}: expected delta {expected}, got {actual} (tolerance {tolerance})"
                );
            } else {
                assert_eq!(
                    emitted.to_bits(),
                    base.to_bits(),
                    "{geometry}: emission changed uncovered pixel {i}, lane {lane}"
                );
            }
        }
    }
    assert!(
        (9..absent.depth.len()).contains(&covered),
        "{geometry}: expected surface and background coverage, got {covered} covered pixels"
    );
}

fn half_store_ulp(value: f32) -> f32 {
    // Use the spacing in the stored value's binade, with a fixed step for
    // subnormals and zero.
    let exponent = i32::from((half::f16::from_f32(value).to_bits() >> 10) & 0x1f);
    2.0_f32.powi((exponent - 25).max(-24))
}

#[test]
fn decal_refuses_a_material_with_only_emission_color() {
    let material = emission_material(None);
    let projected = |material: &SceneMaterial| {
        emission_scene(false, vec![white_texture()], material, true)
            .with_decals(vec![worldrunner_render_plan::SceneDecal {
                material: MaterialHandle::from_raw(0),
                ..super::super::decals::decal()
            }])
            .unwrap()
    };
    crate::draw::PreparedScene::new(&projected(&material)).unwrap();
    let colored = material.with_emission_color(SceneEmissionColor::new(ORANGE).unwrap());
    assert!(matches!(
        crate::draw::PreparedScene::new(&projected(&colored)),
        Err(DrawError::Frame(
            crate::frame::FrameError::UnsupportedEffect("unsupported decal material effect")
        ))
    ));
}

#[test]
fn explicit_black_emission_color_differs_from_an_absent_color() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = context();
    let maps = prepare_test_environment(&context, SceneSpecularConvention::default(), &[0; 6 * 8]);
    let legacy = emission_material(Some(TextureHandle::from_raw(1)));
    let black = legacy.with_emission_color(SceneEmissionColor::new([0; 3]).unwrap());
    for (material, expected) in [
        (black, [0.0; 3]),
        (
            black.without_emission_color(),
            [16.0 / 255.0, 12.0 / 255.0, 20.0 / 255.0],
        ),
    ] {
        let source = emission_scene(
            false,
            vec![
                texels(1, Box::new([16, 12, 20, 255])),
                texels(1, Box::new([255; 4])),
            ],
            &material,
            true,
        );
        let renderer =
            render_with_environment(&context, &source, 1, &maps, &dark_frame(&source, false));
        check_covered_rgb(&context, &renderer, expected);
    }
}

fn half_float_emission_mask(red: half::f16) -> SceneTexture {
    SceneTexture::Texels {
        format: TexelFormat::Rgba16Float,
        color_space: TextureColorSpace::Linear,
        width: 1,
        height: 1,
        mips: 1,
        bytes: [red, half::f16::ZERO, half::f16::ZERO, half::f16::ONE]
            .into_iter()
            .flat_map(half::f16::to_le_bytes)
            .collect(),
    }
}

fn effective_mask_probe(context: &GpuContext) -> ScenePipelines {
    // Classify the actual sampled argument before radiance or HDR output arithmetic.
    // Integer bit tests keep the diagnostic independent of backend NaN comparisons.
    let probe = r"
fn emission_mask_probe(mask: f32) -> vec3<f32> {
    let magnitude = bitcast<u32>(mask) & 0x7fffffffu;
    if magnitude >= 0x7f800000u {
        return vec3<f32>(0.0, 1.0, select(0.0, 1.0, magnitude > 0x7f800000u));
    }
    return vec3<f32>(mask, 0.0, 0.0);
}
";
    emission_probe_pipelines(context, "emission_mask_probe(emission)", probe)
}

fn emission_probe_pipelines(
    context: &GpuContext,
    replacement: &str,
    probe: &str,
) -> ScenePipelines {
    use crate::shader::{ENVIRONMENT_WGSL, TERRAIN_WGSL};

    let call = "scene_emission_radiance(albedo_sample.rgb, emission, packed_emission)";
    assert_eq!(ENVIRONMENT_WGSL.matches(call).count(), 2);
    let source = ENVIRONMENT_WGSL.replace(call, replacement) + probe;
    ScenePipelines::with_environment(
        context.device(),
        crate::renderer::SceneTarget {
            format: TextureFormat::Rgba16Float,
            samples: 1,
        },
        &source,
        TERRAIN_WGSL,
        None,
    )
}

fn center_hdr_rgb(context: &GpuContext, renderer: &FrameRenderer) -> [f32; 3] {
    let center = 16 * 32 + 16;
    assert!(channel(context, renderer.targets().depth().texture(), 0, 0)[center] < 1.0);
    // Read the HDR attachment bytes directly, without another shader touching the result.
    let texture = renderer.targets().scene().texture();
    assert_eq!(texture.format(), TextureFormat::Rgba16Float);
    let bytes = Readback::new(
        context.device(),
        FrameConfig::new([32, 32], texture.format(), 1),
        100_000,
    )
    .unwrap()
    .read(context.device(), context.submission(), texture)
    .unwrap();
    std::array::from_fn(|lane| {
        let start = 8 * center + 2 * lane;
        half::f16::from_le_bytes(bytes[start..start + 2].try_into().unwrap()).to_f32()
    })
}

#[test]
fn explicit_black_emission_stays_zero_with_nonfinite_half_float_masks() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = context();
    let probe = effective_mask_probe(&context);
    let stock = ScenePipelines::new(
        context.device(),
        ScenePipelineOptions::new(TextureFormat::Rgba16Float, 1),
    )
    .unwrap();
    let black = emission_material(Some(TextureHandle::from_raw(1)))
        .with_emission_color(SceneEmissionColor::new([0; 3]).unwrap());
    let read = |red, pipelines| {
        let source = emission_scene(
            false,
            vec![
                texels(1, Box::new([16, 12, 20, 255])),
                half_float_emission_mask(red),
            ],
            &black,
            false,
        );
        let frame = face_on_frame(&source, false);
        center_hdr_rgb(
            &context,
            &draw_forward(&context, &source, &frame, pipelines),
        )
    };
    let finite = read(half::f16::from_f32(0.5), &probe);
    assert_rgb(16 * 32 + 16, finite, [0.5, 0.0, 0.0]);
    let cases = [half::f16::INFINITY, half::f16::NAN];
    for input in cases {
        let [finite, nonfinite, nan] = read(input, &probe);
        eprintln!(
            "half-float mask 0x{:04x} effective sample: finite value={finite:?}, nonfinite={nonfinite}, NaN={nan}",
            input.to_bits(),
        );
    }
    for input in cases {
        let rgb = read(input, &stock);
        assert!(
            rgb.into_iter().all(|lane| lane.abs().to_bits() == 0),
            "explicit black with half-float mask 0x{:04x}: expected zero HDR RGB, got {rgb:?}",
            input.to_bits(),
        );
    }
}

#[test]
fn finite_half_float_mask_adds_emission_to_lit_hdr_rgb() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = context();
    let pipelines = ScenePipelines::new(
        context.device(),
        ScenePipelineOptions::new(TextureFormat::Rgba16Float, 1),
    )
    .unwrap();
    for (geometry, billboard) in [("mesh", false), ("card", true)] {
        let (source, frame) = lit_mask_scene(billboard, half::f16::from_f32(0.5));
        let rgb = center_hdr_rgb(
            &context,
            &draw_forward(&context, &source, &frame, &pipelines),
        );
        assert_eq!(
            rgb.map(f32::to_bits),
            LIT_PLUS_EMISSION.map(f32::to_bits),
            "{geometry}: expected {LIT_PLUS_EMISSION:?}, got {rgb:?}"
        );
    }
}

const LIT_RGB: [f32; 3] = [0.25, 0.375, 0.5];
const LIT_PLUS_EMISSION: [f32; 3] = [1.5, 0.6875, 0.5];

fn lit_mask_scene(billboard: bool, mask: half::f16) -> (RenderScene, FrameUniform) {
    let material = emission_material(Some(TextureHandle::from_raw(1)))
        .with_emission_color(SceneEmissionColor::new(ORANGE).unwrap());
    let source = emission_scene(
        billboard,
        vec![
            texels(1, Box::new([255; 4])),
            half_float_emission_mask(mask),
        ],
        &material,
        false,
    );
    let mut frame = face_on_frame(&source, billboard);
    // White albedo under uniform ambient light gives binary-exact lit RGB.
    frame.ambient_sky = glam::Vec3::from_array(LIT_RGB);
    frame.ambient_ground = frame.ambient_sky;
    (source, frame)
}

#[test]
fn runtime_nonfinite_emission_masks_preserve_lit_hdr_rgb() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = context();
    // Inject at the production helper's argument, after the sampler can sanitize values.
    // The clock carries an XOR delta against the finite texture sample's bits.
    let pipelines = emission_probe_pipelines(
        &context,
        "scene_emission_radiance(albedo_sample.rgb, bitcast<f32>(bitcast<u32>(emission) ^ bitcast<u32>(frame.grading.z)), packed_emission)",
        "",
    );
    let mask = 0.5_f32;
    let cases = [
        (mask, LIT_PLUS_EMISSION),
        (f32::NAN, LIT_RGB),
        (f32::INFINITY, LIT_RGB),
        (f32::NEG_INFINITY, LIT_RGB),
    ];
    let mut failures = Vec::new();
    for (geometry, billboard) in [("mesh", false), ("card", true)] {
        let (source, mut frame) = lit_mask_scene(billboard, half::f16::from_f32(mask));
        for (effective, expected) in cases {
            let bits = effective.to_bits();
            frame.animation_time_milliseconds = mask.to_bits() ^ bits;
            let rgb = center_hdr_rgb(
                &context,
                &draw_forward(&context, &source, &frame, &pipelines),
            );
            if rgb.map(f32::to_bits) != expected.map(f32::to_bits) {
                failures.push((geometry, bits, rgb, expected));
            }
        }
    }
    assert!(
        failures.is_empty(),
        "runtime mask HDR RGB mismatches (geometry, mask bits, actual, expected): {failures:?}"
    );
}

#[path = "emission_tint.rs"]
mod tint;
