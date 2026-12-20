use super::disunity_presentation_screen;
use crate::presentation::{DisunityPresentation, disunity_presentation_prepare};
use std::sync::Arc;
use worldrunner_world_simulation::{
    ComponentDesc, ObjectDesc, ParentSpace,
    presentation::Camera,
    ui::{
        Canvas, CanvasMode, CanvasRenderer, RectTransform, UiExtraUv, UiGeometry, UiVertex,
    },
};

#[test]
fn screen_refresh_at_a_new_size_composes_over_the_stored_plan() {
    let mut store = crate::store::lock_store();
    let world = crate::store::create_world(&mut store).unwrap();
    let session = store.session_mut(world).unwrap();
    let camera = session.native.create_object(ObjectDesc::default()).unwrap();
    session
        .native
        .add_component(camera, ComponentDesc::Camera(Camera::default()))
        .unwrap();
    // An overlay canvas with one renderer, so the UI plan carries the
    // viewport it was prepared at and the stored plan's camera is compared
    // against it when the UI is composed over the plan.
    let root = session.native.create_object(ObjectDesc::default()).unwrap();
    session
        .native
        .add_component(root, ComponentDesc::RectTransform(RectTransform::default()))
        .unwrap();
    session
        .native
        .add_component(
            root,
            ComponentDesc::Canvas(Canvas {
                mode: CanvasMode::ScreenSpaceOverlay,
                ..Default::default()
            }),
        )
        .unwrap();
    let leaf = session.native.create_object(ObjectDesc::default()).unwrap();
    session
        .native
        .set_parent(leaf, Some(root), ParentSpace::KeepLocal)
        .unwrap();
    session
        .native
        .add_component(leaf, ComponentDesc::RectTransform(RectTransform::default()))
        .unwrap();
    let vertices = [
        (-8., -8., 0., 0.),
        (-8., 8., 0., 1.),
        (8., 8., 1., 1.),
        (8., -8., 1., 0.),
    ]
    .map(|(x, y, u, v)| UiVertex {
        position: [x, y, 0.],
        uv: [u, v],
        color: [1.; 4],
        normal: [0.; 3],
        extra_uv: UiExtraUv::default(),
    });
    let geometry = Arc::new(UiGeometry::new(vertices.into(), vec![0, 1, 2, 2, 3, 0]).unwrap());
    session
        .native
        .add_component(
            leaf,
            ComponentDesc::CanvasRenderer(CanvasRenderer {
                geometry: Some(geometry),
                ..Default::default()
            }),
        )
        .unwrap();
    drop(store);

    let mut header = DisunityPresentation::default();
    assert_eq!(
        unsafe { disunity_presentation_prepare(world, 80, 40, 18, &mut header) }.code,
        0
    );
    assert_eq!(header.present, 1);

    // A resize between the full extraction and the screen-only refresh: the
    // stored world plan still carries the old viewport, but the refresh must
    // compose this frame's UI at the new size rather than refuse.
    let mut refreshed = DisunityPresentation::default();
    let result = unsafe { disunity_presentation_screen(world, 160, 40, 18, &mut refreshed) };
    assert_eq!(result.code, 0, "screen refresh at the resized viewport");
    assert_eq!(refreshed.present, 1);
    assert_eq!((refreshed.width, refreshed.height), (160, 40));

    crate::store::destroy_world(&mut crate::store::lock_store(), world).unwrap();
}
