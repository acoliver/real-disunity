use super::*;

const RELIEF_DEPTH_CODE: u8 = 128;
const EMISSION_MASK_CODE: u8 = 102;

fn relief_emission_scene(alpha_mode: SceneAlphaMode, cutout: bool, mapped: bool) -> RenderScene {
    let base = super::super::impostor::relief_scene();
    let mut atlas = SceneImpostor::new(SceneImpostorLayout::AzimuthElevation, [4, 1], 0, true)
        .unwrap()
        .with_relief(TextureHandle::from_raw(2), 3000)
        .unwrap();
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
    if mapped {
        atlas = atlas
            .with_channels(SceneImpostorChannels::RoughTranslucencyEmissionOcclusion)
            .with_material_channels(SceneMaterialChannels {
                self_illumination: TextureChannel::B,
                ..SceneMaterialChannels::PACKED_IMPOSTOR
            })
            .unwrap();
        // RT and SIAO atlases. The packed selector must read B, not its default R
        // or the material's independent G selector.
        textures.push(texels(32, [255, 0, 0, 255].repeat(32).into()));
        textures.push(texels(
            32,
            [0, 255, EMISSION_MASK_CODE, 255].repeat(32).into(),
        ));
    }
    let material = SceneMaterial::new(SceneMaterialParts {
        normal: Some(TextureHandle::from_raw(1)),
        roughness_metallic: mapped.then(|| TextureHandle::from_raw(3)),
        ambient_occlusion: mapped.then(|| TextureHandle::from_raw(4)),
        roughness_micro: 1_000_000,
        alpha_mode,
        ..emission_parts(None)
    })
    .unwrap()
    .with_channels(SceneMaterialChannels {
        self_illumination: TextureChannel::G,
        ..SceneMaterialChannels::default()
    })
    .unwrap()
    .with_impostor(atlas)
    .with_emission_color(SceneEmissionColor::new(ORANGE).unwrap());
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
    let masked = SceneAlphaMode::Mask {
        cutoff_micro: 500_000,
    };
    let source = relief_emission_scene(masked, false, false);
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

    let cutout = relief_emission_scene(masked, true, false);
    let opaque = relief_emission_scene(SceneAlphaMode::Opaque, true, false);
    let mapped = relief_emission_scene(masked, false, true);
    let [full, cutout, opaque, mapped] = [&source, &cutout, &opaque, &mapped]
        .map(|scene| Pixels::read(&context, &draw_forward(&context, scene, &frame, &pipelines)));
    let mapped_rgb = HDR_ORANGE.map(|lane| lane * (f32::from(EMISSION_MASK_CODE) / 255.0));
    // The card spans [12, 20) on both axes. Columns 14 and 15 sample cut texels
    // 2 and 3 in each cell, and columns 16 and 17 sample opaque texels 4 and 5.
    for y in 14..18 {
        for x in 14..18 {
            let i = 32 * y + x;
            check_relief_sample(&full, i, expected_depth, HDR_ORANGE);
            check_relief_sample(&opaque, i, expected_depth, HDR_ORANGE);
            check_relief_sample(&mapped, i, expected_depth, mapped_rgb);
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
                check_relief_sample(&cutout, i, expected_depth, HDR_ORANGE);
            }
        }
    }
}

fn check_relief_sample(pixels: &Pixels, i: usize, expected_depth: f32, expected_rgb: [f32; 3]) {
    assert_rgb(i, pixels.rgb.each_ref().map(|lane| lane[i]), expected_rgb);
    assert!(
        (pixels.depth[i] - expected_depth).abs() < 0.00001,
        "pixel {i}: expected depth {expected_depth}, got {}",
        pixels.depth[i]
    );
}
