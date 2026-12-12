//! What a camera write does to the cached selection.
use super::*;

/// An identical camera write changes nothing the selection can observe, so the cached selection
/// survives without a rescan.
#[test]
fn an_identical_camera_write_keeps_the_selection() {
    let mut world = world();
    let fonts = fonts();
    let (_shallow, shallow) = camera(
        &mut world,
        true,
        Camera {
            depth: 1,
            ..Default::default()
        },
    );
    let (deep_object, deep) = camera(
        &mut world,
        true,
        Camera {
            depth: 9,
            ..Default::default()
        },
    );
    assert_eq!(observe(&mut world, &fonts, "deep first"), Some(deep));
    CAMERA_SCANS.set(0);
    let settings = world.component(deep).unwrap().desc.clone();
    world.set_component(deep, settings).unwrap();
    let _ = ScreenCamera::new(&world).selected().unwrap();
    assert_eq!(CAMERA_SCANS.get(), 0, "an identical camera write rescanned");
    let buffers = CameraBuffers::new(&[render_texture(&mut world)], None).unwrap();
    world.set_camera_buffers(deep, Some(buffers)).unwrap();
    let selected = ScreenCamera::new(&world).selected().unwrap();
    assert_eq!(
        selected.map(|selected| selected.component.handle),
        Some(shallow),
        "a camera that draws to a buffer leaves the screen"
    );
    CAMERA_SCANS.set(0);
    world.set_camera_buffers(deep, Some(buffers)).unwrap();
    let selected = ScreenCamera::new(&world).selected().unwrap();
    assert_eq!(CAMERA_SCANS.get(), 0, "an identical buffer write rescanned");
    assert_eq!(
        selected.map(|selected| selected.component.handle),
        Some(shallow)
    );
    let _ = deep_object;
}

/// A rescan visits the stored cameras, not every component of the world: many non-camera
/// components must not slow or scale the scan.
#[test]
fn a_camera_rescan_visits_cameras_not_the_store() {
    let mut world = world();
    let fillers: Vec<_> = (0..64)
        .map(|index| {
            let object = world.create_object(ObjectDesc::default()).unwrap();
            world
                .add_component(
                    object,
                    ComponentDesc::Light(crate::presentation::Light {
                        enabled: index % 2 == 0,
                        ..Default::default()
                    }),
                )
                .unwrap()
        })
        .collect();
    let (_shallow, _shallow_handle) = camera(
        &mut world,
        true,
        Camera {
            depth: 1,
            ..Default::default()
        },
    );
    let (_deep, deep) = camera(
        &mut world,
        true,
        Camera {
            depth: 9,
            ..Default::default()
        },
    );
    let fonts = fonts();
    assert_eq!(observe(&mut world, &fonts, "two cameras"), Some(deep));
    crate::handles::arena_visits();
    world
        .set_component(
            deep,
            ComponentDesc::Camera(Camera {
                depth: 8,
                ..Default::default()
            }),
        )
        .unwrap();
    let selected = ScreenCamera::new(&world).selected().unwrap();
    assert_eq!(
        selected.map(|selected| selected.component.handle),
        Some(deep)
    );
    assert_eq!(
        crate::handles::arena_visits(),
        0,
        "the camera rescan walked the component store"
    );
    assert_eq!(fillers.len(), 64);
}
