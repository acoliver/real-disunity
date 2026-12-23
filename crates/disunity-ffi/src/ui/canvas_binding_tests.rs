use super::{DisunityCanvas, canvas};
use crate::store::{create_world, destroy_world, lock_store};
use worldrunner_world_simulation::{
    ComponentDesc, ObjectDesc, WorldError,
    presentation::Camera,
    ui::{Canvas, CanvasMode},
};

fn canvas_with_camera(world: u64) -> (worldrunner_world_simulation::ComponentHandle, Canvas) {
    let mut store = lock_store();
    let session = store.session_mut(world).unwrap();
    let camera_object = session.native.create_object(ObjectDesc::default()).unwrap();
    let camera = session
        .native
        .add_component(camera_object, ComponentDesc::Camera(Camera::default()))
        .unwrap();
    let current = Canvas {
        mode: CanvasMode::ScreenSpaceCamera {
            camera,
            orthographic_size: 2.,
            plane_distance: 10.,
        },
        ..Canvas::default()
    };
    (camera, current)
}

fn candidate() -> DisunityCanvas {
    DisunityCanvas {
        mode: 1,
        camera_component: 0,
        enabled: 1,
        orthographic_size: 3.5,
        plane_distance: 12.,
        sorting_order: 7,
        reference_pixels_per_unit: 100.,
        ..DisunityCanvas::default()
    }
}

#[test]
fn zero_camera_identity_preserves_only_the_existing_stale_canvas_camera() {
    let world = create_world(&mut lock_store()).unwrap();
    let (camera, current) = canvas_with_camera(world);
    {
        let mut store = lock_store();
        let session = store.session_mut(world).unwrap();
        session.native.remove_component(camera).unwrap();
        assert!(matches!(
            session.native.component(camera),
            Err(WorldError::StaleComponent(stale)) if stale == camera
        ));
        assert!(session.dispatch.components.identity_of(camera).is_none());
        assert!(session.dispatch.components.get(&0).is_none());
        let canvas_object = session.native.create_object(ObjectDesc::default()).unwrap();
        let canvas_handle = session
            .native
            .add_component(canvas_object, ComponentDesc::Canvas(current))
            .unwrap();

        let updated = canvas(session, current, candidate()).unwrap();
        session
            .native
            .set_component(canvas_handle, ComponentDesc::Canvas(updated))
            .unwrap();
        let ComponentDesc::Canvas(updated) = &session.native.component(canvas_handle).unwrap().desc
        else {
            panic!("canvas component retained its kind")
        };
        assert_eq!(
            updated.mode,
            CanvasMode::ScreenSpaceCamera {
                camera,
                orthographic_size: 3.5,
                plane_distance: 12.,
            }
        );
        assert_eq!(updated.sorting_order, 7);
        assert_eq!(updated.reference_pixels_per_unit, 100.);
    }
    destroy_world(&mut lock_store(), world).unwrap();
}

#[test]
fn zero_camera_identity_does_not_preserve_a_live_unbound_camera() {
    let world = create_world(&mut lock_store()).unwrap();
    let (camera, current) = canvas_with_camera(world);
    {
        let store = lock_store();
        let session = store.session(world).unwrap();
        assert!(session.native.component(camera).is_ok());
        assert!(session.dispatch.components.identity_of(camera).is_none());
        assert!(canvas(session, current, candidate()).is_err());
    }
    destroy_world(&mut lock_store(), world).unwrap();
}

#[test]
fn stale_camera_preservation_keeps_canvas_validation() {
    let world = create_world(&mut lock_store()).unwrap();
    let (camera, current) = canvas_with_camera(world);
    {
        let mut store = lock_store();
        let session = store.session_mut(world).unwrap();
        let canvas_object = session.native.create_object(ObjectDesc::default()).unwrap();
        let canvas_handle = session
            .native
            .add_component(canvas_object, ComponentDesc::Canvas(current))
            .unwrap();
        session.native.remove_component(camera).unwrap();

        let mut invalid = candidate();
        invalid.plane_distance = 0.;
        let updated = canvas(session, current, invalid).unwrap();
        assert!(
            session
                .native
                .set_component(canvas_handle, ComponentDesc::Canvas(updated))
                .is_err()
        );
        assert_eq!(
            session.native.component(canvas_handle).unwrap().desc,
            ComponentDesc::Canvas(current)
        );

        session.dispatch.components.insert(42, camera);
        assert!(canvas(session, current, candidate()).is_err());
        session.dispatch.components.remove(&42);

        let mut unresolved = candidate();
        unresolved.camera_component = 99;
        assert!(canvas(session, current, unresolved).is_err());

        let mut invalid_mode = candidate();
        invalid_mode.mode = 3;
        assert!(canvas(session, current, invalid_mode).is_err());
    }
    destroy_world(&mut lock_store(), world).unwrap();
}
