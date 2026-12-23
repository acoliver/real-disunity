use super::*;
use worldrunner_render_plan::SceneEmissionColor;

#[test]
fn mesh_alpha_composites_explicit_emission_before_display_exposure() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = context();
    let mut effects = effect_parts();
    effects.grading.exposure_micro = 1_500_000;
    let back = Surface {
        alpha: 250_000,
        ..blend(BLUE, 0, SceneBlendKind::Straight)
    };
    let expect = |label: &str, scene: &RenderScene, expected: [f32; 4]| {
        let renderer = render_linear(&context, scene, 1);
        let actual = read_center(&context, renderer.targets().texture());
        assert!(
            actual
                .into_iter()
                .zip(expected)
                .all(|(actual, expected)| (actual - expected).abs() < 0.002),
            "{label}: expected linear {expected:?}, got {actual:?}"
        );
        // Stock HDR applies exposure at display output, not at geometry submission.
        let display = read_hdr_output(&context, &renderer);
        let reinhard = |value: f32| {
            let exposed = 1.5 * value;
            exposed / (1.0 + exposed)
        };
        expect_rgb(
            pixel(&display, TARGET / 2, TARGET / 2),
            std::array::from_fn(|channel| reinhard(expected[channel])),
        );
    };
    let destination = [0.0, 0.0, 0.25, 0.25];
    let baseline = fixture_with_effects(&[back], false, effects.clone());
    expect("background only", &baseline, destination);

    for kind in [
        SceneBlendKind::Straight,
        SceneBlendKind::Premultiplied,
        SceneBlendKind::Additive,
    ] {
        for alpha_factor in [500_000, 0] {
            let front = Surface {
                alpha: alpha_factor,
                ..blend([0, 0, 0, 128], 1_000, kind)
            };
            let scene = fixture_with_effects(&[back, front], false, effects.clone());
            let mut materials = scene.resources().materials().to_vec();
            materials[1] = materials[1].with_emission_color(
                SceneEmissionColor::new([2_000_000, 500_000, 250_000]).unwrap(),
            );
            let scene = scene
                .with_resources(
                    SceneResources::new(scene.resources().textures().to_vec(), materials).unwrap(),
                    scene.geometry().clone(),
                    scene.effects().cloned(),
                )
                .unwrap();
            let alpha = if alpha_factor == 0 { 0.0 } else { 64.0 / 255.0 };
            let expected = if kind == SceneBlendKind::Additive {
                [
                    2.0 * alpha,
                    0.5 * alpha,
                    destination[2] + 0.25 * alpha,
                    destination[3],
                ]
            } else {
                [
                    2.0 * alpha,
                    0.5 * alpha,
                    destination[2],
                    alpha + destination[3] * (1.0 - alpha),
                ]
            };
            expect(
                &format!("{kind:?}, alpha factor {alpha_factor}"),
                &scene,
                expected,
            );
        }
    }
}

#[test]
fn mesh_alpha_composites_masked_emission_above_unit_radiance() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = context();
    let mut effects = effect_parts();
    effects.grading.exposure_micro = 1_500_000;
    let back = Surface {
        alpha: 250_000,
        ..blend(BLUE, 0, SceneBlendKind::Straight)
    };
    let emission = SceneEmissionColor::new([3_000_000, 750_000, 375_000]).unwrap();
    // The red mask is 170/255, so emission becomes [2, .5, .25]. With a = .75,
    // over gives [2a, .5a, .25a + .25(1-a), a + .25(1-a)] on the blue background.
    let over = [1.5, 0.375, 0.25, 0.8125];
    // Additive keeps the destination alpha and adds [2a, .5a, .25a] to its RGB.
    let additive = [1.5, 0.375, 0.4375, 0.25];
    for (kind, expected) in [
        (SceneBlendKind::Straight, over),
        (SceneBlendKind::Premultiplied, over),
        (SceneBlendKind::Additive, additive),
    ] {
        let front = Surface {
            alpha: 750_000,
            ..blend([0, 0, 0, 255], 1_000, kind)
        };
        let scene = fixture_with_effects(&[back, front], false, effects.clone());
        let mut textures = scene.resources().textures().to_vec();
        let mask = TextureHandle::from_raw(u32::try_from(textures.len()).unwrap());
        textures.push(texel([170, 0, 0, 255]));
        let mut materials = scene.resources().materials().to_vec();
        materials[1] = SceneMaterial::new(SceneMaterialParts {
            albedo: materials[1].albedo(),
            normal: None,
            roughness_metallic: None,
            ambient_occlusion: None,
            self_illumination: Some(mask),
            roughness_micro: materials[1].roughness_micro(),
            metalness_micro: materials[1].metalness_micro(),
            alpha_mode: front.mode,
            double_sided: front.double_sided,
        })
        .unwrap()
        .with_alpha_factor(front.alpha)
        .unwrap()
        .with_emission_color(emission);
        let scene = scene
            .with_resources(
                SceneResources::new(textures, materials).unwrap(),
                scene.geometry().clone(),
                scene.effects().cloned(),
            )
            .unwrap();

        let renderer = render_linear(&context, &scene, 1);
        let actual = read_center(&context, renderer.targets().texture());
        assert!(
            actual
                .into_iter()
                .zip(expected)
                .all(|(actual, expected)| (actual - expected).abs() < 0.002),
            "{kind:?}: expected linear {expected:?}, got {actual:?}"
        );
        let display = read_hdr_output(&context, &renderer);
        expect_rgb(
            pixel(&display, TARGET / 2, TARGET / 2),
            std::array::from_fn(|channel| {
                let exposed = 1.5 * expected[channel];
                exposed / (1.0 + exposed)
            }),
        );
    }
}
