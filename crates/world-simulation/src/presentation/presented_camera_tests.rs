//! The camera-only read and the export header pick the same camera.

use super::extraction::{ScreenCamera, extract_world_in, presented_camera, retarget_plan_camera};
use crate::presentation::{Camera, CameraClear};
use crate::{ComponentDesc, ObjectDesc, World, WorldSettings};

const VIEWPORT: [u32; 2] = [80, 60];

fn add_camera(world: &mut World, active: bool, settings: Camera) {
    let object = world
        .create_object(ObjectDesc {
            active,
            ..Default::default()
        })
        .unwrap();
    world
        .add_component(object, ComponentDesc::Camera(settings))
        .unwrap();
}

fn camera_state(world: &World) -> Option<worldrunner_camera::CameraState> {
    presented_camera(world, VIEWPORT)
        .unwrap()
        .map(|(_, state)| state)
}

#[test]
fn presented_camera_matches_the_export_header() {
    let cases: Vec<(&str, Vec<(bool, Camera)>)> = vec![
        ("one active camera", vec![(true, Camera::default())]),
        (
            "deeper camera wins",
            vec![
                (true, Camera::default()),
                (
                    true,
                    Camera {
                        depth: 1,
                        background: [0.25, 0.5, 0.75, 1.],
                        ..Default::default()
                    },
                ),
            ],
        ),
        (
            "clearing camera beats deeper overlay",
            vec![
                (
                    true,
                    Camera {
                        clear: CameraClear::DepthOnly,
                        depth: 5,
                        ..Default::default()
                    },
                ),
                (true, Camera::default()),
            ],
        ),
        (
            "inactive camera presents nothing",
            vec![(false, Camera::default())],
        ),
        ("no camera", Vec::new()),
    ];
    for (name, cameras) in cases {
        let mut world = World::new(WorldSettings::default()).unwrap();
        for (active, settings) in cameras {
            add_camera(&mut world, active, settings);
        }
        let plan = extract_world_in(&ScreenCamera::new(&world), VIEWPORT).unwrap();
        assert_eq!(
            camera_state(&world),
            plan.camera_state,
            "{name}: camera-only read differs from the export header"
        );
    }
}

#[test]
fn retargeted_plan_camera_unprojects_like_a_fresh_extraction_at_the_new_size() {
    let mut world = World::new(WorldSettings::default()).unwrap();
    add_camera(&mut world, true, Camera::default());
    let mut stored = extract_world_in(&ScreenCamera::new(&world), VIEWPORT).unwrap();
    let fresh = extract_world_in(&ScreenCamera::new(&world), [160, 60]).unwrap();
    assert!(retarget_plan_camera(&mut stored, [160, 60]).unwrap());
    assert_eq!(stored.camera_state, fresh.camera_state);
    assert_eq!(stored.camera, fresh.camera);
    // Retargeting again at the same size keeps the view.
    assert!(retarget_plan_camera(&mut stored, [160, 60]).unwrap());
    assert_eq!(stored.camera, fresh.camera);
}
