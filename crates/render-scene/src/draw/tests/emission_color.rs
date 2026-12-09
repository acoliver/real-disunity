use super::*;
use worldrunner_render_plan::{
    SceneEmissionColor, SceneImpostor, SceneImpostorChannels, SceneImpostorLayout,
    SceneMaterialChannels, SceneSpecularConvention, TexelFormat, TextureChannel,
};

const ORANGE: [u32; 3] = [2_500_000, 625_000, 0];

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

fn fixture(billboard: bool, mapped: bool) -> RenderScene {
    let mut textures = vec![texels(1, vec![16, 12, 20, 255].into())];
    if mapped {
        let mask = [[255, 0, 0, 255]; 4].into_iter().chain([[0, 0, 0, 255]; 4]);
        textures.push(texels(8, mask.flatten().collect::<Vec<_>>().into()));
    }
    emission_scene(
        billboard,
        textures,
        &emission_material(mapped.then(|| TextureHandle::from_raw(1)))
            .with_emission_color(SceneEmissionColor::new(ORANGE).unwrap()),
    )
}

fn emission_material(mask: Option<TextureHandle>) -> SceneMaterial {
    SceneMaterial::new(SceneMaterialParts {
        albedo: TextureHandle::from_raw(0),
        normal: None,
        roughness_metallic: None,
        ambient_occlusion: None,
        self_illumination: mask,
        roughness_micro: 500_000,
        metalness_micro: 0,
        alpha_mode: SceneAlphaMode::Opaque,
        double_sided: true,
    })
    .unwrap()
}

fn card_atlas() -> SceneImpostor {
    SceneImpostor::new(SceneImpostorLayout::AzimuthElevation, [1, 1], 0, false).unwrap()
}

fn emission_scene(
    billboard: bool,
    textures: Vec<SceneTexture>,
    material: &SceneMaterial,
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
        effects: Some(
            SceneEffects::new(effect_parts())
                .unwrap()
                .with_ssr(request())
                .unwrap(),
        ),
    })
    .unwrap()
}

fn check_hdr(billboard: bool, mapped: bool) {
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = context();
    let source = fixture(billboard, mapped);
    let frame = dark_frame(&source, billboard);
    let maps = prepare_test_environment(&context, SceneSpecularConvention::default(), &[0; 6 * 8]);
    let renderer = render_with_environment(&context, &source, 1, &maps, &frame);
    let target = renderer.targets().scene().texture();
    let [r, g, b] = [0, 1, 2].map(|lane| channel(&context, target, 0, lane));
    let depth = channel(&context, renderer.targets().depth().texture(), 0, 0);
    let mut orange = 0;
    let mut dark = 0;
    let mut peak = 0.0_f32;
    for (i, _) in depth.iter().enumerate().filter(|(_, d)| **d < 1.0) {
        peak = peak.max(r[i]);
        if (r[i] - 2.5).abs() < 0.002 && (g[i] - 0.625).abs() < 0.002 && b[i].abs() < 0.002 {
            orange += 1;
        }
        if r[i].abs() < 0.002 && g[i].abs() < 0.002 && b[i].abs() < 0.002 {
            dark += 1;
        }
    }
    assert!(
        orange > 8,
        "expected unclamped orange on covered texels; peak red {peak}"
    );
    if mapped {
        assert!(dark > 8, "the zero side of the map must stay dark");
    } else {
        assert_eq!(dark, 0, "constant emission must light the full surface");
    }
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

fn dark_frame(source: &RenderScene, billboard: bool) -> FrameUniform {
    let mut frame = if billboard {
        frame_from(CameraPose {
            eye_millimeters: [0, -4000, 2000],
            target_millimeters: [0, 0, 1000],
        })
    } else {
        frame(source)
    };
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
        assert!(
            actual
                .into_iter()
                .zip(expected)
                .all(|(a, e)| (a - e).abs() < 0.002),
            "covered pixel {i}: expected {expected:?}, got {actual:?}"
        );
        checked += 1;
    }
    assert!(checked > 8);
}

#[test]
fn packed_impostor_emission_color_uses_the_authored_lane_over_the_separate_map() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = context();
    let atlas = card_atlas()
        .with_channels(SceneImpostorChannels::RoughTranslucencyEmissionOcclusion)
        .with_material_channels(SceneMaterialChannels {
            self_illumination: TextureChannel::B,
            ..SceneMaterialChannels::PACKED_IMPOSTOR
        })
        .unwrap();
    let material = SceneMaterial::new(SceneMaterialParts {
        albedo: TextureHandle::from_raw(0),
        normal: None,
        roughness_metallic: Some(TextureHandle::from_raw(1)),
        ambient_occlusion: Some(TextureHandle::from_raw(2)),
        self_illumination: Some(TextureHandle::from_raw(3)),
        roughness_micro: 500_000,
        metalness_micro: 0,
        alpha_mode: SceneAlphaMode::Opaque,
        double_sided: true,
    })
    .unwrap()
    .with_impostor(atlas)
    .with_emission_color(SceneEmissionColor::new(ORANGE).unwrap());
    let source = emission_scene(
        true,
        [
            [16, 12, 20, 255],
            [255, 0, 0, 255],
            [0, 255, 102, 255],
            [255, 0, 0, 255],
        ]
        .map(|rgba| texels(1, Box::new(rgba)))
        .into(),
        &material,
    );
    let maps = prepare_test_environment(&context, SceneSpecularConvention::default(), &[0; 6 * 8]);
    let renderer = render_with_environment(&context, &source, 1, &maps, &dark_frame(&source, true));
    check_covered_rgb(&context, &renderer, [1.0, 0.25, 0.0]);
}

#[test]
fn emission_color_leaves_reflection_environment_and_factor_payloads_identical() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = context();
    let maps = environment(&context);
    let base = fixture(false, false);
    let material = base.resources().materials()[0];
    let other = base
        .with_resources(
            SceneResources::new(
                base.resources().textures().to_vec(),
                vec![
                    material
                        .with_emission_color(SceneEmissionColor::new([0, 0, 2_000_000]).unwrap()),
                ],
            )
            .unwrap(),
            base.geometry().clone(),
            base.effects().cloned(),
        )
        .unwrap();
    let frame = frame(&base);
    let first = render_with_environment(&context, &base, 1, &maps, &frame);
    let second = render_with_environment(&context, &other, 1, &maps, &frame);
    for i in [1, 2] {
        let read = |renderer: &FrameRenderer, lane| {
            channel(
                &context,
                renderer.ssr.as_ref().unwrap().textures()[i],
                0,
                lane,
            )
            .into_iter()
            .map(f32::to_bits)
            .collect::<Vec<_>>()
        };
        assert!(
            read(&first, 0)
                .into_iter()
                .filter(|&bits| f32::from_bits(bits) > 0.0)
                .count()
                > 8
        );
        for lane in 0..4 {
            assert!(
                read(&first, lane) == read(&second, lane),
                "SSR attachment {i} lane {lane}"
            );
        }
    }
    assert_ne!(
        channel(&context, first.targets().scene().texture(), 0, 0),
        channel(&context, second.targets().scene().texture(), 0, 0),
    );
}

#[test]
fn decal_refuses_a_material_with_only_emission_color() {
    let material = emission_material(None);
    let projected = |material: &SceneMaterial| {
        emission_scene(false, vec![white_texture()], material)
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
        (legacy, [16.0 / 255.0, 12.0 / 255.0, 20.0 / 255.0]),
        (black, [0.0; 3]),
    ] {
        let source = emission_scene(
            false,
            vec![
                texels(1, Box::new([16, 12, 20, 255])),
                texels(1, Box::new([255; 4])),
            ],
            &material,
        );
        let renderer =
            render_with_environment(&context, &source, 1, &maps, &dark_frame(&source, false));
        check_covered_rgb(&context, &renderer, expected);
    }
}
