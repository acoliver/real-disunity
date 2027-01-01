use super::*;
use glam::Vec3;

fn tilted_scene(rgba: [u8; 4], stored: bool, mirrored_u: bool, mirrored_v: bool) -> RenderScene {
    let scene = super::normal_frames::normal_scene(
        rgba,
        stored.then_some([MICRO, 0, 0, -MICRO]),
        &super::normal_frames::mapped_material(),
    );
    let mut vertices = scene.geometry().meshes()[0].lods()[0].vertices().to_vec();
    for vertex in &mut vertices {
        vertex.texcoord_micro[0] = -vertex.texcoord_micro[0];
        if mirrored_u {
            vertex.texcoord_micro[0] = -vertex.texcoord_micro[0];
        }
        if mirrored_v {
            vertex.texcoord_micro[1] = -vertex.texcoord_micro[1];
        }
        if stored {
            vertex.tangent_micro = Some([
                if mirrored_u { -MICRO } else { MICRO },
                0,
                0,
                if mirrored_v { MICRO } else { -MICRO },
            ]);
        }
    }
    let lod = SceneMeshLod::new(0, vertices, vec![0, 1, 2, 0, 2, 3], None).unwrap();
    RenderScene::new(SceneParts {
        resources: scene.resources().clone(),
        geometry: SceneGeometry::new(
            vec![SceneMesh::new(vec![lod]).unwrap()],
            scene.geometry().objects().to_vec(),
        )
        .unwrap(),
        terrain: None,
        effects: scene.effects().cloned(),
    })
    .unwrap()
}

fn assert_derived_matches_stored(
    rgba: [u8; 4],
    expected: Vec3,
    mirrored_u: bool,
    mirrored_v: bool,
) {
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = context();
    let layouts =
        ScenePipelines::new(context.device(), ScenePipelineOptions::new(COLOR_FORMAT, 1)).unwrap();
    let frame = FrameUniform {
        background_far_plane_meters: 0.0,
        sun_irradiance: Vec3::ZERO,
        ambient_sky: Vec3::splat(0.4),
        ambient_ground: Vec3::splat(0.4),
        ..frame_from(CameraPose {
            eye_millimeters: [0, 0, 3_000],
            target_millimeters: [0, 0, 0],
        })
    };
    for source in super::foliage::geometry_sources().iter().take(3) {
        let images = [false, true].map(|stored| {
            let scene = tilted_scene(rgba, stored, mirrored_u, mirrored_v);
            let gpu =
                upload_scene(context.device(), context.submission(), &scene, &layouts).unwrap();
            gpu.set_frame(context.submission(), frame);
            super::foliage::pass_color(
                &context,
                &gpu,
                &layouts,
                &super::normal_frames::diagnostic(source),
                "fs_opaque",
            )
        });
        super::normal_frames::assert_normal(&images[0], expected);
        super::normal_frames::assert_normal(&images[1], expected);
        let center = (32 * TARGET as usize + 32) * 4;
        assert_eq!(
            &images[0][center..center + 3],
            &images[1][center..center + 3],
            "derived and stored frames differ for UV signs ({mirrored_u}, {mirrored_v})"
        );
    }
}

#[test]
fn derived_frames_match_glTF_frames_for_x_tilt_and_uv_orientations() {
    let rgba = [191, 128, 231, 255];
    let x = 191.0 / 255.0 * 2.0 - 1.0;
    let z = (1.0 - x * x).sqrt();
    for (mirrored_u, mirrored_v) in [(false, false), (true, false), (false, true)] {
        let expected = Vec3::new(if mirrored_u { -x } else { x }, 0.0, z);
        assert_derived_matches_stored(rgba, expected, mirrored_u, mirrored_v);
    }
}

#[test]
fn derived_frames_match_glTF_frames_for_y_tilt() {
    let rgba = [128, 191, 231, 255];
    let y = 191.0 / 255.0 * 2.0 - 1.0;
    let z = (1.0 - y * y).sqrt();
    assert_derived_matches_stored(rgba, Vec3::new(0.0, -y, z), false, false);
    assert_derived_matches_stored(rgba, Vec3::new(0.0, y, z), false, true);
}

#[test]
fn receiver_card_normal_variant_uses_prepared_derivatives() {
    let source = crate::scene_metadata::receiver::cards::source(crate::shader::ENVIRONMENT_WGSL);
    assert!(source.contains("scene_card_cotangent_frame"));
    assert!(source.contains("sample_normal_prepared"));
    // geometry_sources() contains forward, normal-forward, normal-prepared and shadow shaders.
    // Receiver cards need the receiver's private card inputs and pipeline, so pass_color cannot draw them.
    assert_eq!(super::foliage::geometry_sources().len(), 4);
}
