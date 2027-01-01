use super::*;
use glam::Vec3;
use worldrunner_camera::{ViewConvention, ViewHandedness};

fn tilted_scene(rgba: [u8; 4], stored: bool, mirrored_u: bool, mirrored_v: bool) -> RenderScene {
    let tangent = stored.then_some([
        if mirrored_u { -MICRO } else { MICRO },
        0,
        0,
        if mirrored_u == mirrored_v {
            -MICRO
        } else {
            MICRO
        },
    ]);
    let base =
        super::normal_frames::normal_scene(rgba, tangent, &super::normal_frames::mapped_material());
    let mut vertices = quad().lods()[0].vertices().to_vec();
    for vertex in &mut vertices {
        if mirrored_u {
            vertex.texcoord_micro[0] = -vertex.texcoord_micro[0];
        }
        if mirrored_v {
            vertex.texcoord_micro[1] = -vertex.texcoord_micro[1];
        }
        vertex.tangent_micro = tangent;
    }
    let lod = SceneMeshLod::new(0, vertices, vec![0, 1, 2, 0, 2, 3], None).unwrap();
    RenderScene::new(SceneParts {
        resources: base.resources().clone(),
        geometry: SceneGeometry::new(
            vec![SceneMesh::new(vec![lod]).unwrap()],
            base.geometry().objects().to_vec(),
        )
        .unwrap(),
        terrain: None,
        effects: base.effects().cloned(),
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
        sun_irradiance: Vec3::splat(4.0),
        ambient_sky: Vec3::ZERO,
        ambient_ground: Vec3::ZERO,
        background_far_plane_meters: 0.0,
        ..FrameUniform::new(&view, Some(&effects())).unwrap()
    }
}

fn lit_case_checks(
    context: &GpuContext,
    layouts: &ScenePipelines,
    tilt: &str,
    rgba: [u8; 4],
    directions: [Vec3; 2],
    flags: (bool, bool, bool),
) {
    let (mirrored_u, mirrored_v, left_handed) = flags;
    let center = (32 * TARGET as usize + 32) * 4;
    let gpu_pair = [true, false].map(|stored| {
        let scene = tilted_scene(rgba, stored, mirrored_u, mirrored_v);
        upload_scene(context.device(), context.submission(), &scene, layouts).unwrap()
    });
    let brighter = if tilt == "x" {
        usize::from(mirrored_u)
    } else {
        usize::from(!mirrored_v)
    };
    let mut stored_px = [[0u8; 3]; 2];
    let mut derived_px = [[0u8; 3]; 2];
    for (index, direction) in directions.into_iter().enumerate() {
        let frame = lit_frame(direction, left_handed);
        if left_handed {
            assert_eq!(frame.front_face(), wgpu::FrontFace::Cw);
        }
        let stored_img = draw_resident(context, &gpu_pair[0], layouts, &frame);
        let derived_img = draw_resident(context, &gpu_pair[1], layouts, &frame);
        if left_handed {
            assert!(lit_pixels(&stored_img) > 0);
            assert!(lit_pixels(&derived_img) > 0);
        }
        stored_px[index] = stored_img[center..center + 3].try_into().unwrap();
        derived_px[index] = derived_img[center..center + 3].try_into().unwrap();
    }
    assert!(
        stored_px[brighter][0] < 250 && stored_px[brighter][0] > stored_px[1 - brighter][0] + 40,
        "{tilt} tilt stored lighting UV ({mirrored_u},{mirrored_v}) lh={left_handed}: {stored_px:?}"
    );
    assert!(
        derived_px[brighter][0] < 250 && derived_px[brighter][0] > derived_px[1 - brighter][0] + 40,
        "{tilt} tilt derived lighting UV ({mirrored_u},{mirrored_v}) lh={left_handed}: {derived_px:?}"
    );
    for index in 0..2 {
        assert!(
            derived_px[index]
                .iter()
                .zip(stored_px[index])
                .all(|(a, b)| a.abs_diff(b) <= 1),
            "{tilt} tilt UV ({mirrored_u},{mirrored_v}) lh={left_handed} dir {index}: derived {:?}, stored {:?}",
            derived_px[index],
            stored_px[index]
        );
    }
}

fn assert_lit_matches_stored(rgba: [u8; 4], left_handed: bool) {
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = context();
    let layouts =
        ScenePipelines::new(context.device(), ScenePipelineOptions::new(COLOR_FORMAT, 1)).unwrap();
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
                lit_case_checks(
                    &context,
                    &layouts,
                    tilt,
                    rgba,
                    directions,
                    (mirrored_u, mirrored_v, left_handed),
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
        let images = [true, false].map(|stored| {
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
        let [stored, derived] = images.each_ref().map(|image| &image[center..center + 3]);
        // Screen derivatives can round an 8-bit channel to the neighbouring code.
        assert!(
            stored.iter().zip(derived).all(|(a, b)| a.abs_diff(*b) <= 1),
            "UV signs ({mirrored_u}, {mirrored_v}): stored {stored:?}, derived {derived:?}"
        );
    }
}

#[test]
fn derived_frames_match_stored_frames_for_x_tilt_and_uv_orientations() {
    let rgba = [191, 128, 231, 255];
    let x: f32 = 191.0 / 255.0 * 2.0 - 1.0;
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
    let y: f32 = 191.0 / 255.0 * 2.0 - 1.0;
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
