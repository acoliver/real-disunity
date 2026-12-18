//! Base-shader attachment comparisons with rejected quad neighbours and cascaded casters.
#[path = "card_rejection_boundaries.rs"]
mod boundaries;
use super::*;
use worldrunner_render_plan::{
    SceneAtlasSampling, SceneDecal, SceneDecalAxis, SceneDecalColorModifier, SceneDecalMapping,
    SceneDecalReceivers, SceneDecalWriteMask, SceneFadeBand, SceneImpostorChannels,
};

fn atlas(kind: u32) -> SceneTexture {
    let mut bytes = Vec::new();
    for level in 0..6 {
        let size = (48_u32 >> level).max(1);
        for y in 0..size {
            for x in 0..size {
                let a = u8::try_from((x * 31 + y * 13 + level * 47) % 256).unwrap();
                let b = u8::try_from((x * 7 + y * 29 + level * 19) % 256).unwrap();
                let texel = match kind {
                    0 => [a, b, 180, if (x + y) % 5 == 0 { 0 } else { a }],
                    1 => [115 + a / 10, 115 + b / 10, 230, 255],
                    2 => [a / 2, b, 128, 255],
                    3 => [80 + a / 2, 30 + b / 2, 90, 255],
                    _ => [a / 5, 80 + b / 2, 60, 255],
                };
                bytes.extend_from_slice(&texel);
            }
        }
    }
    SceneTexture::Texels {
        format: TexelFormat::Rgba8Unorm,
        color_space: TextureColorSpace::Linear,
        width: 48,
        height: 48,
        mips: 6,
        bytes: bytes.into(),
    }
}

fn materials(first: u32) -> Vec<SceneMaterial> {
    (0..4)
        .map(|index| {
            let mut atlas = SceneImpostor::new(
                SceneImpostorLayout::HemisphericalOctahedral,
                [3, 3],
                10_000,
                true,
            )
            .unwrap()
            .with_sampling(SceneAtlasSampling::Implicit)
            .with_pass_cutoffs(
                if index < 2 { 500_000 } else { 250_000 },
                if index < 2 { 470_000 } else { 230_000 },
            )
            .unwrap();
            if index % 2 == 0 {
                atlas = atlas
                    .with_relief(TextureHandle::from_raw(first + 2), 130)
                    .unwrap();
            }
            if index < 2 {
                atlas =
                    atlas.with_channels(SceneImpostorChannels::RoughTranslucencyEmissionOcclusion);
            }
            SceneMaterial::new(SceneMaterialParts {
                albedo: TextureHandle::from_raw(first),
                normal: Some(TextureHandle::from_raw(first + 1)),
                roughness_metallic: Some(TextureHandle::from_raw(first + 3)),
                ambient_occlusion: Some(TextureHandle::from_raw(first + 4)),
                self_illumination: Some(TextureHandle::from_raw(first + 4)),
                roughness_micro: 650_000,
                metalness_micro: 170_000,
                alpha_mode: SceneAlphaMode::Mask {
                    cutoff_micro: 500_000,
                },
                double_sided: true,
            })
            .unwrap()
            .with_features(worldrunner_render_plan::SceneMaterialFeatures {
                tint: worldrunner_render_plan::SceneTint::WHITE,
                ambient_occlusion: worldrunner_render_plan::SceneAmbientOcclusion::UNOCCLUDED,
                wind: Some(
                    worldrunner_render_plan::SceneWind::new(
                        SceneDirection::new([1_000_000, 0, 0]).unwrap(),
                        100,
                        1000,
                        0,
                    )
                    .unwrap(),
                ),
                layer: None,
                translucency: None,
            })
            .unwrap()
            .with_impostor(atlas)
            .with_translucency(650_000)
            .unwrap()
        })
        .collect()
}

fn cards(material: u32, mesh: u32) -> Vec<SceneObject> {
    (0_u32..72)
        .flat_map(|i| {
            let object = SceneObject::new(
                SceneTransform {
                    position_millimeters: [
                        OFFSET[0] + i64::from(i % 9) * 320 - 1_300,
                        OFFSET[1] + i64::from(i / 9) * 500 - 1_500,
                        450,
                    ],
                    ..identity()
                },
                MeshHandle::from_raw(mesh),
                MaterialHandle::from_raw(material + i % 4),
            );
            // Two materials share the same plane, so the first card's holes must not
            // consume the second card's stencil ownership.
            let tie = SceneObject::new(
                *object.transform(),
                MeshHandle::from_raw(mesh),
                MaterialHandle::from_raw(material + (i + 2) % 4),
            );
            let band = match i % 6 {
                0 => SceneFadeBand::new(0, 1).unwrap(),
                1 => SceneFadeBand::new(100_000, 100_000).unwrap(),
                2 => SceneFadeBand::new(7_000, 12_000).unwrap(),
                3 => SceneFadeBand::new(7_000, 12_000)
                    .unwrap()
                    .with_terminal_fade(),
                4 => SceneFadeBand::new(8_000, 8_000).unwrap(),
                _ => SceneFadeBand::new(8_000, 8_000)
                    .unwrap()
                    .with_terminal_fade(),
            };
            [object.with_fade(band), tie]
        })
        .collect()
}

pub(super) fn fixture() -> RenderScene {
    let base = sloped(false);
    let mut textures = base.resources().textures().to_vec();
    let decal_normal = u32::try_from(textures.len()).unwrap();
    textures.push(SceneTexture::Texels {
        format: TexelFormat::Rg8Unorm,
        color_space: TextureColorSpace::Linear,
        width: 2,
        height: 2,
        mips: 1,
        bytes: vec![127, 127, 140, 116, 110, 145, 135, 120].into(),
    });
    let first = u32::try_from(textures.len()).unwrap();
    textures.extend((0..5).map(atlas));
    let mut resources = base.resources().materials().to_vec();
    let material = u32::try_from(resources.len()).unwrap();
    resources.extend(materials(first));
    let decal_material = u32::try_from(resources.len()).unwrap();
    resources.push(
        SceneMaterial::new(SceneMaterialParts {
            albedo: TextureHandle::from_raw(first),
            normal: Some(TextureHandle::from_raw(decal_normal)),
            roughness_metallic: Some(TextureHandle::from_raw(first + 3)),
            ambient_occlusion: None,
            self_illumination: None,
            roughness_micro: 650_000,
            metalness_micro: 170_000,
            alpha_mode: SceneAlphaMode::Opaque,
            double_sided: true,
        })
        .unwrap(),
    );
    let mut meshes = base.geometry().meshes().to_vec();
    let mesh = u32::try_from(meshes.len()).unwrap();
    meshes.push(impostor::relief_scene().geometry().meshes()[0].clone());
    let source = RenderScene::new(SceneParts {
        resources: SceneResources::new(textures, resources).unwrap(),
        geometry: SceneGeometry::new(meshes, cards(material, mesh)).unwrap(),
        terrain: base.terrain().cloned(),
        effects: base.effects().cloned(),
    })
    .unwrap();
    source
        .with_decals(vec![SceneDecal {
            priority: 0,
            transform: SceneTransform {
                position_millimeters: [OFFSET[0], OFFSET[1], 500],
                ..identity()
            },
            dimensions_millimeters: [6_000, 6_000, 4_000],
            material: MaterialHandle::from_raw(decal_material),
            axis: SceneDecalAxis::Y,
            edge_fade_micro: 100_000,
            angle_cutoff_micro: 0,
            angle_fade_micro: 200_000,
            receivers: SceneDecalReceivers::MESH,
            mapping: SceneDecalMapping {
                double_sided: true,
                ..Default::default()
            },
            color_modifier: SceneDecalColorModifier::default(),
            write_mask: SceneDecalWriteMask::ALL,
            alpha_test_cutoff_micro: Some(100_000),
        }])
        .unwrap()
}

#[test]
fn card_rejection_fixture_uses_supported_decals() {
    crate::draw::decals::validate_decal_materials(&fixture()).unwrap();
}

#[test]
fn gpu_paired_card_rejection_matches_base_all_attachment_bytes() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = context();
    let source = fixture();
    let mut total = 0;
    for bias in [0.0, 0.012] {
        for distance in [8_000, 16_000, 31_997] {
            let mut pose = receiver_pose();
            pose.eye_millimeters[1] = OFFSET[1] - distance;
            let old = frame_at_pose_motion(
                &context,
                &source,
                Some(ReceiverReference::LateCardRejection),
                bias,
                pose,
                true,
            );
            let new = frame_at_pose_motion(&context, &source, None, bias, pose, true);
            assert_eq!(old.len(), new.len());
            assert!(
                new[5].iter().any(|byte| *byte != 0),
                "wind must write nonzero velocity"
            );
            let casters = &new[new.len() - 3];
            assert!(
                casters.chunks_exact(4).any(|p| p != 1.0_f32.to_le_bytes()),
                "cascades must contain casters"
            );
            assert!(
                new[new.len() - 2].iter().any(|byte| *byte != 0),
                "receiver payload must be populated"
            );
            for (attachment, (a, b)) in old.iter().zip(&new).enumerate() {
                let differences: Vec<_> = a
                    .iter()
                    .zip(b)
                    .enumerate()
                    .filter(|(_, (a, b))| a != b)
                    .take(8)
                    .collect();
                if !differences.is_empty() {
                    println!(
                        "CARD_REJECTION_DIFF distance={distance} bias={bias} attachment={attachment} first={differences:?}"
                    );
                }
            }
            for (attachment, (old, new)) in old.iter().zip(new).enumerate() {
                assert_eq!(old.len(), new.len());
                assert_eq!(
                    old.iter().zip(&new).filter(|(a, b)| a != b).count(),
                    0,
                    "distance={distance} bias={bias} attachment={attachment}"
                );
                total += old.len();
            }
        }
    }
    println!("CARD_REJECTION_BASE_BYTES {total}");
}

/// Bytes of attachments that differ between two frames, per attachment.
fn differing_bytes(old: &[Vec<u8>], new: &[Vec<u8>]) -> Vec<usize> {
    assert_eq!(old.len(), new.len());
    old.iter()
        .zip(new)
        .map(|(a, b)| {
            assert_eq!(a.len(), b.len());
            a.iter().zip(b).filter(|(a, b)| a != b).count()
        })
        .collect()
}

/// The relief card reject discards only quads the reused depth's Equal test refuses, so every
/// attachment matches the same frame drawn without it. The rows stand behind one another and
/// every card has a coplanar twin, so the poses cover occluded cards and exact depth ties.
#[test]
fn gpu_relief_card_reject_matches_reused_depth_all_attachment_bytes() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = context();
    let source = fixture();
    for bias in [0.0, 0.012] {
        for distance in [4_000, 8_000, 16_000, 31_997, 64_000] {
            let mut pose = receiver_pose();
            pose.eye_millimeters[1] = OFFSET[1] - distance;
            let frame =
                |reference| frame_at_pose_motion(&context, &source, reference, bias, pose, true);
            let old = frame(Some(ReceiverReference::WithoutCardReject));
            let new = frame(None);
            assert!(
                new[new.len() - 2].iter().any(|byte| *byte != 0),
                "receiver payload must be populated"
            );
            let differences = differing_bytes(&old, &new);
            assert!(
                differences.iter().all(|count| *count == 0),
                "distance={distance} bias={bias} differing bytes per attachment={differences:?}"
            );
        }
    }
}

/// A reject whose compare always holds discards every relief card quad, so the colour differs
/// from the frame without the reject. Equality in the test above is then a result of the compare
/// and of a reject that reaches the frame through the read-only depth at (2,5).
#[test]
fn gpu_forced_relief_card_reject_removes_the_cards() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = context();
    if context.adapter().get_info().backend == wgpu::Backend::Gl
        || context
            .device()
            .limits()
            .max_sampled_textures_per_shader_stage
            < 16
    {
        println!("CARD_REJECT_SKIPPED device has no room for the Opaque depth");
        return;
    }
    let source = fixture();
    let mut pose = receiver_pose();
    pose.eye_millimeters[1] = OFFSET[1] - 8_000;
    let frame =
        |reference| frame_at_pose_motion(&context, &source, Some(reference), 0.0, pose, true);
    let old = frame(ReceiverReference::WithoutCardReject);
    let new = frame(ReceiverReference::ForcedCardReject);
    let differences = differing_bytes(&old, &new);
    println!("CARD_REJECT_FORCED_DIFF {differences:?}");
    assert!(
        differences[0] > 0,
        "forced reject must remove the cards' colour"
    );
}

#[test]
fn scene_blend_depth_write_with_paired_relief_rejection() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = context();
    let base = relief_occluder_fixture();
    let objects = base.geometry().objects();
    let [card, occluder] = objects[objects.len() - 2..] else {
        unreachable!()
    };
    let background = &objects[..objects.len() - 2];
    let mut pose = receiver_pose();
    pose.eye_millimeters[1] = OFFSET[1] - 8_000;
    let frame = |extra: &[SceneObject]| {
        let source = base
            .with_objects_and_effects([background, extra].concat(), base.effects().cloned())
            .unwrap();
        frame_at_pose_motion(
            &context,
            &source,
            Some(ReceiverReference::ForcedCardReject),
            0.0,
            pose,
            false,
        )
    };
    let empty = frame(&[]);
    let card_only = frame(&[card]);
    let blocker = frame(&[occluder]);
    let both = frame(&[card, occluder]);
    assert!(differing_bytes(&blocker, &both)[0] > 100);
    check_relief_coverage(&[empty, card_only, blocker, both]);
}

fn check_relief_coverage(frames: &[Vec<Vec<u8>>; 4]) {
    let [empty, card, blocker, both] = frames;
    let mut visible = 0;
    let mut occluded = 0;
    let depth = |frame: &[Vec<u8>], index: usize| {
        f32::from_le_bytes(frame[1][index * 4..index * 4 + 4].try_into().unwrap())
    };
    for (i, card_color) in card[0].chunks_exact(8).enumerate() {
        let card_depth = depth(card, i);
        let empty_depth = depth(empty, i);
        if card_depth >= empty_depth {
            continue;
        }
        let blocker_depth = depth(blocker, i);
        let actual_color = &both[0][i * 8..i * 8 + 8];
        if blocker_depth < card_depth {
            assert_eq!(
                depth(both, i).to_bits(),
                blocker_depth.to_bits(),
                "occluded card depth at {i}"
            );
            assert_eq!(
                actual_color,
                &blocker[0][i * 8..i * 8 + 8],
                "occluded card color at {i}"
            );
            occluded += 1;
        } else if blocker_depth.to_bits() == empty_depth.to_bits()
            && card_color != &empty[0][i * 8..i * 8 + 8]
        {
            assert_eq!(
                depth(both, i).to_bits(),
                card_depth.to_bits(),
                "visible relief depth at {i}"
            );
            assert!(
                within_one_half_ulp(actual_color, card_color),
                "visible relief color at {i}: {actual_color:?} != {card_color:?}"
            );
            visible += 1;
        }
    }
    assert!(
        visible > 16 && occluded > 16,
        "covered {visible}, occluded {occluded}"
    );
}

fn relief_occluder_fixture() -> RenderScene {
    use worldrunner_render_plan::{SceneBlend, SceneBlendKind};
    let base = fixture();
    let relief = impostor::relief_scene();
    let mut textures = base.resources().textures().to_vec();
    let texture = u32::try_from(textures.len()).unwrap();
    textures.extend_from_slice(relief.resources().textures());
    let mut materials = base.resources().materials().to_vec();
    let material_at = u32::try_from(materials.len()).unwrap();
    let atlas = SceneImpostor::new(SceneImpostorLayout::AzimuthElevation, [4, 1], 0, true)
        .unwrap()
        .with_relief(TextureHandle::from_raw(texture + 2), 300)
        .unwrap();
    let material = |alpha_mode| {
        SceneMaterial::new(SceneMaterialParts {
            albedo: TextureHandle::from_raw(texture),
            normal: matches!(alpha_mode, SceneAlphaMode::Blend(_))
                .then_some(TextureHandle::from_raw(texture + 1)),
            roughness_metallic: None,
            ambient_occlusion: None,
            self_illumination: None,
            roughness_micro: 800_000,
            metalness_micro: 0,
            alpha_mode,
            double_sided: true,
        })
        .unwrap()
    };
    materials.push(
        material(SceneAlphaMode::Blend(SceneBlend {
            depth_write: true,
            ..SceneBlend::new(SceneBlendKind::Straight)
        }))
        .with_impostor(atlas)
        .with_alpha_factor(500_000)
        .unwrap(),
    );
    materials.push(material(SceneAlphaMode::Opaque));
    let mut meshes = base.geometry().meshes().to_vec();
    let mesh_at = u32::try_from(meshes.len()).unwrap();
    meshes.extend([relief.geometry().meshes()[0].clone(), card(None)]);
    let mut objects = base.geometry().objects().to_vec();
    for (index, position, scale) in [
        (0, [OFFSET[0], OFFSET[1] - 4_900, 650], 1_350_000),
        (1, [OFFSET[0] - 550, OFFSET[1] - 5_600, 1_200], 600_000),
    ] {
        objects.push(
            SceneObject::new(
                SceneTransform::from_uniform_scale(position, scale),
                MeshHandle::from_raw(mesh_at + index),
                MaterialHandle::from_raw(material_at + index),
            )
            .with_casts_shadow(false),
        );
    }
    RenderScene::new(SceneParts {
        resources: SceneResources::new(textures, materials).unwrap(),
        geometry: SceneGeometry::new(meshes, objects).unwrap(),
        terrain: base.terrain().cloned(),
        effects: base.effects().cloned(),
    })
    .unwrap()
    .with_decals(base.decals().to_vec())
    .unwrap()
}

/// Whether two RGBA16F texels match within one unit in the last place per channel. Lavapipe
/// builds differ in the last bit of blended half floats (GitHub's runner wrote 0x38BE where the
/// gate writes 0x38BF), which says nothing about whether the relief was drawn.
fn within_one_half_ulp(actual: &[u8], expected: &[u8]) -> bool {
    actual.len() == expected.len()
        && actual
            .chunks_exact(2)
            .zip(expected.chunks_exact(2))
            .all(|(a, e)| {
                u16::from_le_bytes([a[0], a[1]]).abs_diff(u16::from_le_bytes([e[0], e[1]])) <= 1
            })
}
