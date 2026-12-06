#![cfg(feature = "ui")]
//! The texture coordinates a canvas mesh sets beyond `u` and `v` of its first set (the third and
//! fourth components, and the four of the second set) reach the UI draw at the corner they
//! belong to, after the quad reorder and across a clip.
use std::sync::Arc;

use worldrunner_world_simulation::ui::{
    Canvas, CanvasMode, CanvasRenderer, FontBook, RectTransform, UiExtraUv, UiGeometry, UiLimits,
    UiVertex,
    contribution::extract_ui,
    presentation::{UiDraw, UiPresentation},
};
use worldrunner_world_simulation::{
    ComponentDesc, ObjectDesc, ObjectHandle, ParentSpace, World, WorldSettings,
};

fn rectangle(world: &mut World, parent: Option<ObjectHandle>) -> ObjectHandle {
    let object = world.create_object(ObjectDesc::default()).unwrap();
    world
        .add_component(
            object,
            ComponentDesc::RectTransform(RectTransform::default()),
        )
        .unwrap();
    world
        .set_parent(object, parent, ParentSpace::KeepLocal)
        .unwrap();
    object
}

fn extra(uv0_zw: [f32; 2], uv1: [f32; 4]) -> UiExtraUv {
    UiExtraUv { uv0_zw, uv1 }
}

/// The extra coordinates of the four vertices of `mesh`, in the usual UI quad's vertex order:
/// lower left, upper left, upper right, lower right. All differ in every component.
fn mesh_extras() -> [UiExtraUv; 4] {
    [
        extra([0.1, 0.2], [1., 2., 3., 4.]),
        extra([0.3, 0.4], [8., 6., 7., 5.]),
        extra([0.5, 0.9], [9., 10., 12., 11.]),
        extra([0.7, 0.6], [13., 15., 14., 16.]),
    ]
}

/// A 100 by 100 quad around the origin, listed lower left, upper left, upper right, lower
/// right, so the quad reorder puts the corners in lower left, lower right, upper right, upper
/// left order.
fn mesh() -> Arc<UiGeometry> {
    let corners = [
        (-50., -50., 0., 0.),
        (-50., 50., 0., 1.),
        (50., 50., 1., 1.),
        (50., -50., 1., 0.),
    ];
    let vertices = corners
        .iter()
        .zip(mesh_extras())
        .map(|(&(x, y, u, v), extra_uv)| UiVertex {
            position: [x, y, 0.],
            normal: [0.; 3],
            uv: [u, v],
            color: [1.; 4],
            extra_uv,
        })
        .collect();
    Arc::new(UiGeometry::new(vertices, vec![0, 1, 2, 2, 3, 0]).unwrap())
}

fn draws_of(clip: Option<[f32; 4]>) -> Vec<UiDraw> {
    let mut world = World::new(WorldSettings::default()).unwrap();
    let canvas = rectangle(&mut world, None);
    let settings = Canvas {
        mode: CanvasMode::ScreenSpaceOverlay,
        ..Canvas::default()
    };
    world
        .add_component(canvas, ComponentDesc::Canvas(settings))
        .unwrap();
    let element = rectangle(&mut world, Some(canvas));
    let renderer = CanvasRenderer {
        geometry: Some(mesh()),
        clip_rect: clip,
        ..CanvasRenderer::default()
    };
    world
        .add_component(element, ComponentDesc::CanvasRenderer(renderer))
        .unwrap();
    let fonts = FontBook::new(UiLimits::default()).unwrap();
    let plan = extract_ui(&world, &fonts, [800, 600]).unwrap();
    UiPresentation::from_plan(&plan).draws
}

fn near(actual: UiExtraUv, expected: UiExtraUv) {
    let (a, e) = (actual.to_array(), expected.to_array());
    for (a, e) in a.iter().zip(e) {
        assert!((a - e).abs() < 1e-4, "{actual:?} is not {expected:?}");
    }
}

fn blend(a: UiExtraUv, b: UiExtraUv) -> UiExtraUv {
    let (a, b) = (a.to_array(), b.to_array());
    UiExtraUv::from_array(std::array::from_fn(|i| f32::midpoint(a[i], b[i])))
}

#[test]
fn a_quad_keeps_the_extra_texture_coordinates_of_each_corner_after_the_reorder() {
    let draws = draws_of(None);
    assert_eq!(draws.len(), 1);
    let [ll, ul, ur, lr] = mesh_extras();
    for (actual, expected) in draws[0].extra_uv.into_iter().zip([ll, lr, ur, ul]) {
        near(actual, expected);
    }
}

#[test]
fn a_clipped_quad_blends_the_extra_texture_coordinates_to_its_cut_corners() {
    let draws = draws_of(Some([-50., -50., 50., 100.]));
    assert_eq!(draws.len(), 1);
    let [ll, ul, ur, lr] = mesh_extras();
    let expected = [ll, blend(ll, lr), blend(ul, ur), ul];
    for (actual, expected) in draws[0].extra_uv.into_iter().zip(expected) {
        near(actual, expected);
    }
}
