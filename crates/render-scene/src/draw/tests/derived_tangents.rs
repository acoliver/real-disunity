use super::*;
use glam::Vec3;
use worldrunner_camera::{ViewConvention, ViewHandedness};

fn tilted_scene(rgba: [u8; 4], stored: bool, mirrored_u: bool, mirrored_v: bool) -> RenderScene {
    let scene = super::normal_frames::normal_scene(
        rgba,
        stored.then_some([
            if mirrored_u { -MICRO } else { MICRO },
            0,
            0,
            if mirrored_u == mirrored_v {
                -MICRO
            } else {
                MICRO
            },
        ]),
        &super::normal_frames::mapped_material(),
    );
    let mut vertices = scene.geometry().meshes()[0].lods()[0].vertices().to_vec();
    for vertex in &mut vertices {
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
                if mirrored_u == mirrored_v {
                    -MICRO
                } else {
                    MICRO
                },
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

fn lit_frame(direction: Vec3, left_handed: bool) -> FrameUniform {
    let viewport = Viewport {
        width: TARGET,
        height: TARGET,
    };
    let view = if left_handed {
        SceneView::with_convention(
            pose(),
            camera(),
            viewport,
            ViewConvention {
                handedness: ViewHandedness::DirectXLeftHanded,
            },
        )
        .unwrap()
    } else {
        SceneView::new(pose(), camera(), viewport).unwrap()
    };
    FrameUniform {
        sun_direction: direction.normalize(),
        sun_irradiance: Vec3::splat(0.35),
        ambient_sky: Vec3::ZERO,
        ambient_ground: Vec3::ZERO,
        background_far_plane_meters: 0.0,
        ..FrameUniform::new(&view, Some(&effects())).unwrap()
    }
}

fn assert_lit_matches_stored(rgba: [u8; 4], left_handed: bool) {
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = context();
    let layouts =
        ScenePipelines::new(context.device(), ScenePipelineOptions::new(COLOR_FORMAT, 1)).unwrap();
    let center = (32 * TARGET as usize + 32) * 4;
    for (tilt, rgba, directions) in [
        (
            "x",
            rgba,
            [Vec3::new(1.0, 0.0, 1.0), Vec3::new(-1.0, 0.0, 1.0)],
        ),
        (
            "y",
            [128, 191, 231, 255],
            [Vec3::new(0.0, 1.0, 1.0), Vec3::new(0.0, -1.0, 1.0)],
        ),
    ] {
        for mirrored_u in [false, true] {
            for mirrored_v in [false, true] {
                let scene_pair =
                    [false, true].map(|stored| tilted_scene(rgba, stored, mirrored_u, mirrored_v));
                let gpu_pair = scene_pair.map(|scene| {
                    upload_scene(context.device(), context.submission(), &scene, &layouts).unwrap()
                });
                let x = f32::from(rgba[if tilt == "x" { 0 } else { 1 }]) / 255.0 * 2.0 - 1.0;
                let z = (1.0 - x * x).sqrt();
                let expected = if tilt == "x" {
                    Vec3::new(if mirrored_u { -x } else { x }, 0.0, z)
                } else {
                    Vec3::new(0.0, if mirrored_v { x } else { -x }, z)
                };
                let toward = if tilt == "x" {
                    if mirrored_u { 1 } else { 0 }
                } else if mirrored_v {
                    0
                } else {
                    1
                };
                let mut pixels = [[0u8; 3]; 2];
                for (index, direction) in directions.into_iter().enumerate() {
                    let frame = lit_frame(direction, left_handed);
                    if left_handed {
                        assert_eq!(frame.front_face(), wgpu::FrontFace::Cw);
                    }
                    for stored in 0..2 {
                        let image = draw_resident(&context, &gpu_pair[stored], &layouts, &frame);
                        if stored == 0 {
                            pixels[index] = image[center..center + 3].try_into().unwrap();
                        } else {
                            assert!(
                                image[center..center + 3]
                                    .iter()
                                    .zip(pixels[index])
                                    .all(|(a, b)| a.abs_diff(b) <= 1),
                                "{tilt} tilt, UV ({mirrored_u},{mirrored_v}), direction {index}: derived {:?}, stored {:?}",
                                &image[center..center + 3],
                                pixels[index]
                            );
                            if left_handed {
                                assert!(lit_pixels(&image) > 0);
                            }
                        }
                    }
                    if index == 0 {
                        continue;
                    }
                }
                let brighter = if tilt == "x" {
                    if mirrored_u { 1 } else { 0 }
                } else if mirrored_v {
                    0
                } else {
                    1
                };
                assert!(
                    pixels[brighter][0] > pixels[1 - brighter][0] + 20,
                    "{tilt} tilt stored lighting should follow expected normal {expected:?}: {pixels:?}"
                );
            }
        }
    }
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
    for source in super::foliage::geometry_sources().iter().take(3) {
        let images = [false, true].map(|stored| {
            let scene = tilted_scene(rgba, stored, mirrored_u, mirrored_v);
            let gpu =
                upload_scene(context.device(), context.submission(), &scene, &layouts).unwrap();
            gpu.set_frame(
                context.submission(),
                FrameUniform {
                    background_far_plane_meters: 0.0,
                    sun_irradiance: Vec3::ZERO,
                    ambient_sky: Vec3::splat(0.4),
                    ambient_ground: Vec3::splat(0.4),
                    ..frame_from(pose())
                },
            );
            super::foliage::pass_color(
                &context,
                &gpu,
                &layouts,
                &super::normal_frames::diagnostic(source),
                "fs_opaque",
            )
        });
        let center = (32 * TARGET as usize + 32) * 4;
        super::normal_frames::assert_normal(&images[0], expected);
        super::normal_frames::assert_normal(&images[1], expected);
        assert_eq!(
            &images[0][center..center + 3],
            &images[1][center..center + 3],
            "derived and stored frames differ for UV signs ({mirrored_u}, {mirrored_v})"
        );
    }
}

#[test]
fn derived_frames_match_stored_frames_for_x_tilt_and_uv_orientations() {
    let rgba = [191, 128, 231, 255];
    let x = 191.0 / 255.0 * 2.0 - 1.0;
    let z = (1.0 - x * x).sqrt();
    for (mirrored_u, mirrored_v) in [(false, false), (true, false), (false, true), (true, true)] {
        assert_derived_matches_stored(
            rgba,
            Vec3::new(if mirrored_u { -x } else { x }, 0.0, z),
            mirrored_u,
            mirrored_v,
        );
    }
}

#[test]
fn derived_frames_match_stored_frames_for_y_tilt_and_uv_orientations() {
    let rgba = [128, 191, 231, 255];
    let y = 191.0 / 255.0 * 2.0 - 1.0;
    let z = (1.0 - y * y).sqrt();
    for (mirrored_u, mirrored_v) in [(false, false), (true, false), (false, true), (true, true)] {
        assert_derived_matches_stored(
            rgba,
            Vec3::new(0.0, if mirrored_v { y } else { -y }, z),
            mirrored_u,
            mirrored_v,
        );
    }
}

#[test]
fn derived_normal_maps_match_stored_tangents_in_lit_frames() {
    assert_lit_matches_stored([191, 128, 231, 255], false);
}

#[test]
fn derived_normal_maps_match_stored_tangents_with_left_handed_camera() {
    assert_lit_matches_stored([191, 128, 231, 255], true);
}
