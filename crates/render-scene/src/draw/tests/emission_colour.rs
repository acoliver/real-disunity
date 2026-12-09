use super::*;
use worldrunner_render_plan::{
    SceneEmissionColour, SceneImpostor, SceneImpostorLayout, TexelFormat,
};

const ORANGE: [u32; 3] = [2_500_000, 625_000, 0];

fn fixture(billboard: bool, mapped: bool) -> RenderScene {
    let texels = |width, bytes| SceneTexture::Texels {
        format: TexelFormat::Rgba8Unorm,
        color_space: TextureColorSpace::Linear,
        width,
        height: 1,
        mips: 1,
        bytes,
    };
    let albedo = texels(1, vec![16, 12, 20, 255].into());
    let mut textures = vec![albedo];
    if mapped {
        let mask = [[255, 0, 0, 255]; 4].into_iter().chain([[0, 0, 0, 255]; 4]);
        textures.push(texels(8, mask.flatten().collect::<Vec<_>>().into()));
    }
    let material = SceneMaterial::new(SceneMaterialParts {
        albedo: TextureHandle::from_raw(0),
        normal: None,
        roughness_metallic: None,
        ambient_occlusion: None,
        self_illumination: mapped.then(|| TextureHandle::from_raw(1)),
        roughness_micro: 500_000,
        metalness_micro: 0,
        alpha_mode: SceneAlphaMode::Opaque,
        double_sided: true,
    })
    .unwrap()
    .with_emission_colour(SceneEmissionColour::new(ORANGE).unwrap());
    let material = if billboard {
        material.with_impostor(
            SceneImpostor::new(SceneImpostorLayout::AzimuthElevation, [1, 1], 0, false).unwrap(),
        )
    } else {
        material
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
    let mut frame = frame(&source);
    if billboard {
        frame = frame_from(CameraPose {
            eye_millimeters: [0, -4000, 2000],
            target_millimeters: [0, 0, 1000],
        });
    }
    frame.sun_irradiance = glam::Vec3::ZERO;
    frame.ambient_sky = glam::Vec3::ZERO;
    frame.ambient_ground = glam::Vec3::ZERO;
    let maps = prepare_test_environment(&context, Default::default(), &[0; 6 * 8]);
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
fn mapped_emission_colour_reaches_the_hdr_forward_target() {
    check_hdr(false, true);
}

#[test]
fn mapped_emission_colour_reaches_the_hdr_card_target() {
    check_hdr(true, true);
}

#[test]
fn constant_emission_colour_needs_no_texture() {
    check_hdr(false, false);
}
