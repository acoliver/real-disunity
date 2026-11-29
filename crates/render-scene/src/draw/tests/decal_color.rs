use super::{capture, capture_gpu, decal, source, srgb, texel};
use crate::draw::{
    ScenePipelines,
    tests::{context, frame_from, pose},
};
use crate::renderer::ScenePipelineOptions;
use crate::test_support::upload_scene;
use crate::view::CameraPose;
use glam::Vec3;
use worldrunner_render_plan::{
    MaterialHandle, SceneDecalAlphaMode, SceneDecalColorModifier, SceneResources,
};

#[test]
fn decal_tint_and_opacity_match_independent_interior_pixel_oracle() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = context();
    for edge in [false, true] {
        let base = source(false, false);
        for alpha in [100_u8, 128, 134, 150] {
            let mut textures = base.resources().textures().to_vec();
            textures[1] = texel([102, 51, 26, alpha]);
            let scene = base
                .with_resources(
                    SceneResources::new(textures, base.resources().materials().to_vec()).unwrap(),
                    base.geometry().clone(),
                    None,
                )
                .unwrap();
            let mut d = decal();
            d.dimensions_millimeters = [4000; 3];
            d.edge_fade_micro = 0;
            d.color_modifier.rgb_scale_micro = [1_770_000, 250_000, 500_000];
            d.color_modifier.opacity_micro = 500_000;
            if edge {
                d.color_modifier.alpha_mode = SceneDecalAlphaMode::OpacityEdge;
            }
            let alpha = f32::from(alpha) / 255.0;
            let weight = if edge {
                let t = ((alpha - 0.5) / 0.05).clamp(0.0, 1.0);
                t * t * (3.0 - 2.0 * t)
            } else {
                alpha * 0.5
            };
            let tint = Vec3::new(102.0 * 1.77, 51.0 * 0.25, 26.0 * 0.5);
            let expected = Vec3::new(51.0, 102.0, 153.0).lerp(tint, weight) / 255.0;
            for samples in [1, 4] {
                let pixels = capture(&context, &scene.with_decals(vec![d]).unwrap(), samples);
                for (x, y) in [(30, 30), (32, 32), (34, 34)] {
                    let offset = (y * 64 + x) * 4;
                    for (actual, expected) in
                        pixels[offset..offset + 3].iter().zip(expected.to_array())
                    {
                        assert!((f32::from(*actual) - srgb(expected) * 255.0).abs() < 1.5);
                    }
                }
            }
        }
    }
}

#[test]
fn modifier_only_replace_updates_each_slot_without_rebuilding_palettes() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = context();
    let d = decal();
    let scene = source(false, false).with_decals(vec![d]).unwrap();
    let pipelines = ScenePipelines::new(
        context.device(),
        ScenePipelineOptions::new(crate::offscreen::OffscreenTarget::SCENE_FORMAT, 1),
    )
    .unwrap();
    let mut gpu = upload_scene(context.device(), context.submission(), &scene, &pipelines).unwrap();
    let frame = frame_from(pose());
    let mut before = Vec::new();
    for slot in 0..gpu.decals.buffers.len() {
        gpu.select_frame_slot(slot);
        before.push((
            gpu.decals.prepare(&frame, &gpu.frame_buffer),
            gpu.decals.group(),
        ));
    }
    let mut tinted = d;
    tinted.color_modifier.rgb_scale_micro = [1_770_000, 0, 500_000];
    tinted.color_modifier.opacity_micro = 500_000;
    tinted.color_modifier.alpha_mode = SceneDecalAlphaMode::OpacityEdge;
    let buffers = gpu.decals.buffers.clone();
    gpu.set_decal_placements(vec![(0, tinted)]).unwrap();
    let expected = capture(&context, &scene.with_decals(vec![tinted]).unwrap(), 1);
    for (slot, (bytes, group)) in before.iter().enumerate() {
        gpu.select_frame_slot(slot);
        let updated = gpu.decals.prepare(&frame, &gpu.frame_buffer);
        assert_ne!(*bytes, updated);
        assert_eq!(*group, gpu.decals.group());
        assert_eq!(
            expected,
            capture_gpu(&context, &mut gpu, &pipelines, 1, true)
        );
    }
    assert_eq!(buffers, gpu.decals.buffers);
    gpu.set_decal_placements(vec![(0, d)]).unwrap();
    for (slot, (bytes, group)) in before.iter().enumerate() {
        gpu.select_frame_slot(slot);
        assert_eq!(*bytes, gpu.decals.prepare(&frame, &gpu.frame_buffer));
        assert_eq!(*group, gpu.decals.group());
    }
}

#[test]
fn camera_moves_between_decals_of_different_materials_keep_each_slots_palette() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = context();
    let base = source(false, false);
    let mut materials = base.resources().materials().to_vec();
    materials.push(materials[1]);
    let scene = base
        .with_resources(
            SceneResources::new(base.resources().textures().to_vec(), materials).unwrap(),
            base.geometry().clone(),
            None,
        )
        .unwrap();
    let near = decal();
    let mut far = near;
    far.material = MaterialHandle::from_raw(2);
    far.transform.position_millimeters[0] = 1_000_000;
    let scene = scene.with_decals(vec![near, far]).unwrap();
    let pipelines = ScenePipelines::new(
        context.device(),
        ScenePipelineOptions::new(crate::offscreen::OffscreenTarget::SCENE_FORMAT, 1),
    )
    .unwrap();
    let mut gpu = upload_scene(context.device(), context.submission(), &scene, &pipelines).unwrap();
    let sees_near = frame_from(pose());
    let sees_far = frame_from(CameraPose {
        eye_millimeters: [1_000_000, -2000, 2000],
        target_millimeters: [1_000_000, 0, 0],
    });
    for slot in 0..gpu.decals.buffers.len() {
        gpu.select_frame_slot(slot);
        let near_bytes = gpu.decals.prepare(&sees_near, &gpu.frame_buffer);
        let group = gpu.decals.group();
        let far_bytes = gpu.decals.prepare(&sees_far, &gpu.frame_buffer);
        assert_ne!(
            near_bytes, far_bytes,
            "the two views select different decals"
        );
        assert_eq!(group, gpu.decals.group(), "slot {slot} rebuilt its palette");
        assert_eq!(
            near_bytes,
            gpu.decals.prepare(&sees_near, &gpu.frame_buffer)
        );
        assert_eq!(group, gpu.decals.group(), "slot {slot} rebuilt its palette");
    }
}

fn unmodified_source(source: &str) -> String {
    let call = "let colored = scene_decal_color(sample, decal.color_modifier, (decal.selection.w & 1048576u) != 0u);";
    assert_eq!(source.matches(call).count(), 1);
    source.replace(call, "let colored = sample;")
}

#[test]
fn default_modifier_preserves_rendered_bytes_against_unmodified_shader() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = context();
    let object = unmodified_source(crate::shader::ENVIRONMENT_WGSL);
    let terrain = unmodified_source(crate::shader::TERRAIN_WGSL);
    for samples in [1, 4] {
        let original = ScenePipelines::with_environment(
            context.device(),
            crate::renderer::SceneTarget {
                format: crate::offscreen::OffscreenTarget::SCENE_FORMAT,
                samples,
            },
            &object,
            &terrain,
            None,
        );
        for terrain_receiver in [false, true] {
            let scene = source(false, terrain_receiver)
                .with_decals(vec![decal()])
                .unwrap();
            let mut gpu =
                upload_scene(context.device(), context.submission(), &scene, &original).unwrap();
            let expected = capture_gpu(&context, &mut gpu, &original, samples, true);
            // The default modifier multiplies by one in a different compiled shader, so the two
            // renders hold the same ideal value and may round one code apart.
            worldrunner_render_gpu::tolerance_test_support::assert_paths_agree(
                &expected,
                &capture(&context, &scene, samples),
                &format!("default modifier, samples={samples} terrain={terrain_receiver}"),
            );
        }
    }
}

#[test]
fn modifier_blends_before_forward_lighting_and_material_metadata_like_baked_texels() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = context();
    for terrain in [false, true] {
        let scene = source(false, terrain);
        let with_texel = |rgba| {
            let mut textures = scene.resources().textures().to_vec();
            textures[1] = texel(rgba);
            scene
                .with_resources(
                    SceneResources::new(textures, scene.resources().materials().to_vec()).unwrap(),
                    scene.geometry().clone(),
                    Some(crate::draw::tests::effects()),
                )
                .unwrap()
        };
        let mut d = decal();
        d.dimensions_millimeters = [4000; 3];
        d.edge_fade_micro = 0;
        d.color_modifier.rgb_scale_micro = [2_000_000, 500_000, 1_250_000];
        d.color_modifier.opacity_micro = 500_000;
        let actual = with_texel([64, 128, 80, 128]).with_decals(vec![d]).unwrap();
        d.color_modifier = SceneDecalColorModifier::default();
        let expected = with_texel([128, 64, 100, 64]).with_decals(vec![d]).unwrap();
        for samples in [1, 4] {
            // The modifier scales the texel by dyadic or near-dyadic factors that equal the baked
            // texel in exact arithmetic; the f32 products can differ by an ulp, so the renders hold
            // the same ideal value and may round one code apart.
            worldrunner_render_gpu::tolerance_test_support::assert_paths_agree(
                &capture(&context, &actual, samples),
                &capture(&context, &expected, samples),
                &format!("modifier versus baked texel, samples={samples} terrain={terrain}"),
            );
        }
        let pipelines = material_metadata_pipelines(&context);
        let mut actual_gpu =
            upload_scene(context.device(), context.submission(), &actual, &pipelines).unwrap();
        let mut expected_gpu = upload_scene(
            context.device(),
            context.submission(),
            &expected,
            &pipelines,
        )
        .unwrap();
        worldrunner_render_gpu::tolerance_test_support::assert_paths_agree(
            &capture_gpu(&context, &mut actual_gpu, &pipelines, 1, true),
            &capture_gpu(&context, &mut expected_gpu, &pipelines, 1, true),
            &format!("modifier versus baked material metadata, terrain={terrain}"),
        );
        // The comparisons above hold for any error common to both paths (a colour scale applied
        // after the modifier reaches the baked texel too), so the decal albedo is also checked
        // against the ideal blend: base (51, 102, 153) lerped to the modified texel (128, 64, 100)
        // at weight 128/255 * 0.5. Each channel moves by at least 1.2 codes under a 10% colour
        // error, above the 0.625 code store bound, and the albedo-only metadata output has no
        // lighting or half intermediate between the blend and the store.
        let albedo = &channel_pipelines(&context)[0];
        let mut gpu =
            upload_scene(context.device(), context.submission(), &actual, albedo).unwrap();
        assert_interior_within_store(
            &capture_gpu(&context, &mut gpu, albedo, 1, true),
            Vec3::new(51.0, 102.0, 153.0).lerp(Vec3::new(128.0, 64.0, 100.0), 128.0 / 255.0 * 0.5)
                / 255.0,
            &format!("modifier albedo, terrain={terrain}"),
        );
    }
}

fn assert_interior_within_store(pixels: &[u8], expected: Vec3, context: &str) {
    for (x, y) in [(30, 30), (32, 32), (34, 34)] {
        let offset = (y * 64 + x) * 4;
        for (code, linear) in pixels[offset..offset + 3].iter().zip(expected.to_array()) {
            worldrunner_render_gpu::tolerance_test_support::assert_code_within(
                *code,
                worldrunner_render_gpu::tolerance_test_support::encoded_steps(
                    f64::from(linear),
                    true,
                ),
                0.0,
                &format!("{context} pixel={x},{y}"),
            );
        }
    }
}

#[test]
fn opacity_edge_thresholds_angle_faded_alpha_for_mesh_and_terrain() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = context();
    let metadata = channel_pipelines(&context);
    for terrain in [false, true] {
        let base = partial_angle_source(terrain);
        for opacity in [500_000, 625_000, 700_000] {
            let mut d = decal();
            d.dimensions_millimeters = [4000; 3];
            d.edge_fade_micro = 0;
            d.angle_cutoff_micro = 788_854;
            d.angle_fade_micro = 211_146;
            d.color_modifier.alpha_mode = SceneDecalAlphaMode::OpacityEdge;
            d.color_modifier.opacity_micro = opacity;
            let expected = partial_angle_oracle(terrain, opacity);
            let scene = base.with_decals(vec![d]).unwrap();
            for samples in [1, 4] {
                assert_interior(&capture(&context, &scene, samples), expected[0]);
            }
            for (pipelines, expected) in metadata.iter().zip(expected) {
                let mut gpu =
                    upload_scene(context.device(), context.submission(), &scene, pipelines)
                        .unwrap();
                assert_interior(
                    &capture_gpu(&context, &mut gpu, pipelines, 1, true),
                    expected,
                );
            }
        }
    }
}

fn partial_angle_source(terrain: bool) -> worldrunner_render_plan::RenderScene {
    use worldrunner_render_plan::{
        SceneAlphaMode, SceneMaterial, SceneMaterialParts, TextureHandle,
    };
    let base = source(true, terrain);
    let mut textures = base.resources().textures().to_vec();
    textures[1] = texel([204, 51, 26, 204]);
    textures.push(worldrunner_render_plan::SceneTexture::Texels {
        format: worldrunner_render_plan::TexelFormat::Rg8Unorm,
        color_space: worldrunner_render_plan::TextureColorSpace::Linear,
        width: 1,
        height: 1,
        mips: 1,
        bytes: vec![128, 191].into(),
    });
    textures.push(texel([51, 249, 204, 255]));
    let mut materials = base.resources().materials().to_vec();
    materials[1] = SceneMaterial::new(SceneMaterialParts {
        albedo: TextureHandle::from_raw(1),
        normal: Some(TextureHandle::from_raw(4)),
        roughness_metallic: Some(TextureHandle::from_raw(5)),
        ambient_occlusion: None,
        self_illumination: None,
        roughness_micro: 900_000,
        metalness_micro: 100_000,
        alpha_mode: SceneAlphaMode::Opaque,
        double_sided: false,
    })
    .unwrap()
    .with_alpha_factor(600_000)
    .unwrap();
    base.with_resources(
        SceneResources::new(textures, materials).unwrap(),
        base.geometry().clone(),
        None,
    )
    .unwrap()
}

fn partial_angle_oracle(terrain: bool, opacity: u32) -> [Vec3; 3] {
    let geometric = Vec3::new(-0.5, 0.0, 1.0).normalize();
    let angle = (geometric.z - 0.788_854) / 0.211_146;
    assert!((angle - 0.5).abs() < 0.000_01);
    let lower = 1.0 - f32::from(u16::try_from(opacity / 1000).unwrap()) / 1000.0;
    let t = ((0.8 * angle - lower) / 0.05).clamp(0.0, 1.0);
    let weight = t * t * (3.0 - 2.0 * t) * 0.6;
    if opacity == 500_000 {
        assert_eq!(weight.to_bits(), 0.0_f32.to_bits());
    }
    let albedo = Vec3::new(51.0, 102.0, 153.0).lerp(Vec3::new(204.0, 51.0, 26.0), weight) / 255.0;
    let x = 1.0 / 255.0;
    let y = 127.0 / 255.0;
    let detail = Vec3::new(y, -x, (1.0_f32 - x * x - y * y).sqrt());
    let corrected = glam::Quat::from_rotation_arc(Vec3::Z, geometric) * detail;
    let receiver = if terrain {
        let tangent = Vec3::Z.cross(geometric).normalize();
        let bitangent = geometric.cross(tangent);
        (tangent * x + bitangent * x + geometric * (1.0_f32 - 2.0 * x * x).sqrt()).normalize()
    } else {
        geometric
    };
    let normal = receiver.lerp(corrected, weight).normalize() * 0.5 + Vec3::splat(0.5);
    let properties = Vec3::new(1.0, 0.0, 0.0).lerp(Vec3::new(0.2, 0.8, 0.0), weight);
    [albedo, normal, properties]
}

fn assert_interior(pixels: &[u8], expected: Vec3) {
    for (x, y) in [(30, 30), (32, 32), (34, 34)] {
        let offset = (y * 64 + x) * 4;
        for (actual, linear) in pixels[offset..offset + 3].iter().zip(expected.to_array()) {
            assert!(
                (f32::from(*actual) - srgb(linear) * 255.0).abs() < 2.0,
                "pixel={x},{y} actual={actual} expected={linear}"
            );
        }
    }
}

fn material_metadata_pipelines(context: &crate::device::GpuContext) -> ScenePipelines {
    metadata_pipelines(
        context,
        "vec4<f32>(mix(vec3<f32>(0.04), albedo.rgb, metalness), roughness)",
        "vec4<f32>(mix(vec3<f32>(0.04), projected.albedo, projected.properties.y), projected.properties.x)",
    )
}

fn metadata_pipelines(
    context: &crate::device::GpuContext,
    object_output: &str,
    terrain_output: &str,
) -> ScenePipelines {
    let object = crate::shader::ENVIRONMENT_WGSL
        .replace("fn fs_relief_opaque(", "fn unused_relief_opaque(")
        .replace("fn fs_relief_masked(", "fn unused_relief_masked(")
        .replace("fn fs_opaque(", "fn unused_opaque(")
        .replace("fn fs_masked(", "fn unused_masked(");
    let object = format!(
        "{object}\n{}",
        crate::scene_metadata::single_fragment(object_output)
    );
    let terrain = crate::shader::TERRAIN_WGSL.replace(
        "return vec4<f32>(apply_exposure(apply_height_fog(colour, input.world_position)), 1.0);",
        &format!("return {terrain_output};"),
    );
    ScenePipelines::with_environment(
        context.device(),
        crate::renderer::SceneTarget {
            format: crate::offscreen::OffscreenTarget::SCENE_FORMAT,
            samples: 1,
        },
        &object,
        &terrain,
        None,
    )
}

fn channel_pipelines(context: &crate::device::GpuContext) -> [ScenePipelines; 3] {
    [
        metadata_pipelines(
            context,
            "vec4<f32>(albedo.rgb, 1.0)",
            "vec4<f32>(projected.albedo, 1.0)",
        ),
        metadata_pipelines(
            context,
            "vec4<f32>(normal * 0.5 + 0.5, 1.0)",
            "vec4<f32>(projected.normal * 0.5 + 0.5, 1.0)",
        ),
        metadata_pipelines(
            context,
            "vec4<f32>(roughness, metalness, 0.0, 1.0)",
            "vec4<f32>(projected.properties, 0.0, 1.0)",
        ),
    ]
}

#[test]
fn opacity_edge_with_disabled_albedo_and_alpha_test_matches_scalar_oracle() {
    use worldrunner_render_plan::{SceneDecalNormalFrame, SceneDecalWriteMask};
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = context();
    let pipelines = channel_pipelines(&context);
    for terrain in [false, true] {
        let base = partial_angle_source(terrain);
        let receiver = partial_angle_oracle(terrain, 500_000);
        for mask in [4, 6] {
            for (cutoff, accepted) in [(350_000, true), (450_000, false)] {
                let mut d = decal();
                d.dimensions_millimeters = [4000; 3];
                d.edge_fade_micro = 0;
                d.angle_cutoff_micro = 788_854;
                d.angle_fade_micro = 211_146;
                d.mapping.normal_frame = SceneDecalNormalFrame::ReceiverWorld;
                d.color_modifier = SceneDecalColorModifier {
                    rgb_scale_micro: [0, 4_000_000, 2_000_000],
                    opacity_micro: 625_000,
                    alpha_mode: SceneDecalAlphaMode::OpacityEdge,
                };
                d.write_mask = SceneDecalWriteMask::from_bits(mask);
                d.alpha_test_cutoff_micro = Some(cutoff);
                let mut expected = if accepted {
                    partial_angle_oracle(terrain, 625_000)
                } else {
                    receiver
                };
                expected[0] = receiver[0];
                if mask & 2 == 0 {
                    expected[1] = receiver[1];
                }
                let scene = base.with_decals(vec![d]).unwrap();
                for (pipeline, expected) in pipelines.iter().zip(expected) {
                    let mut gpu =
                        upload_scene(context.device(), context.submission(), &scene, pipeline)
                            .unwrap();
                    assert_interior(
                        &capture_gpu(&context, &mut gpu, pipeline, 1, true),
                        expected,
                    );
                }
            }
        }
    }
}
