//! A prepared frame is not reused while bodies interpolate: advancing the clock moves the drawn
//! poses even when no fixed step runs and no feed row is written.
use super::*;
use crate::scheduling::{DisunityAdvance, disunity_world_advance};
use glam::Vec2;
use worldrunner_world_simulation::{
    ObjectDesc,
    physics2d::{Body2d, Interpolation},
    presentation::{Camera, Sprite, SpritePlacement, SpriteRenderer},
};

fn moving_world(interpolation: Interpolation) -> u64 {
    let mut store = crate::lock_store();
    let world = crate::store::create_world(&mut store).unwrap();
    let native = &mut store.session_mut(world).unwrap().native;
    let camera = native.create_object(ObjectDesc::default()).unwrap();
    native
        .add_component(camera, ComponentDesc::Camera(Camera::default()))
        .unwrap();
    let object = native.create_object(ObjectDesc::default()).unwrap();
    native
        .add_component(
            object,
            ComponentDesc::Body2d(Body2d {
                velocity: Vec2::new(10., 0.),
                gravity_scale: 0.,
                interpolation,
                ..Default::default()
            }),
        )
        .unwrap();
    native
        .add_component(
            object,
            ComponentDesc::Sprite(SpriteRenderer {
                sprite: Some(Sprite {
                    identity: 0,
                    texture: 1,
                    rect: [0., 0., 1., 1.],
                    pivot: [0.5, 0.5],
                    pixels_per_unit: 1.,
                    texture_size: [1, 1],
                    placement: SpritePlacement::FullRect,
                }),
                ..Default::default()
            }),
        )
        .unwrap();
    world
}

/// Advances `numerator / denominator` seconds; the fixed step is 1/50 s.
fn advance(world: u64, numerator: u64, denominator: u64) {
    let mut out = DisunityAdvance::default();
    let result = unsafe { disunity_world_advance(world, numerator, denominator, &mut out) };
    assert_eq!(result.code, 0);
    assert_eq!(out.kind, 0);
}

fn prepare(world: u64, token: u64) -> DisunityPrepareFromBase {
    let mut request = DisunityPrepareFromBase {
        revision: 1,
        viewport_width: 80,
        viewport_height: 40,
        glyph_floor: 18,
        token,
        ..Default::default()
    };
    let mut header = DisunityPresentation::default();
    let result =
        unsafe { disunity_presentation_prepare_from_base(world, &mut request, &mut header) };
    assert_eq!(result.code, 0);
    assert_eq!(header.quads, 1);
    request
}

fn corners(world: u64) -> [f32; 12] {
    let mut q = DisunityQuad::default();
    assert_eq!(
        unsafe { disunity_presentation_quad(world, 0, &mut q) }.code,
        0
    );
    [
        q.p0_x, q.p0_y, q.p0_z, q.p1_x, q.p1_y, q.p1_z, q.p2_x, q.p2_y, q.p2_z, q.p3_x, q.p3_y,
        q.p3_z,
    ]
}

/// Prepares after three fixed steps, advances 5 ms (no fixed step runs), prepares from the
/// returned token, and returns that status with its corners and a fresh frame's corners.
fn second_prepare_after_partial_advance(
    interpolation: Interpolation,
) -> (u32, [f32; 12], [f32; 12]) {
    let world = moving_world(interpolation);
    advance(world, 7, 100);
    let first = prepare(world, 0);
    let before = corners(world);
    advance(world, 5, 1000);
    let second = prepare(world, first.token);
    let reused = corners(world);
    let fresh = prepare(world, 0);
    assert_eq!(fresh.status, 0);
    let expected = corners(world);
    crate::store::destroy_world(&mut crate::lock_store(), world).unwrap();
    if interpolation == Interpolation::Interpolate {
        assert_ne!(
            before, expected,
            "the interpolated sprite moved with the clock"
        );
    }
    (second.status, reused, expected)
}

#[test]
fn interpolating_bodies_refuse_a_reused_frame_after_an_advance_without_a_step() {
    let (status, reused, fresh) = second_prepare_after_partial_advance(Interpolation::Interpolate);
    assert_ne!(status, 1, "the frame moved with the clock");
    assert_eq!(reused, fresh);
}

#[test]
fn bodies_without_interpolation_still_reuse_the_frame_after_an_advance_without_a_step() {
    let (status, reused, fresh) = second_prepare_after_partial_advance(Interpolation::None);
    assert_eq!(status, 1);
    assert_eq!(reused, fresh);
}

fn moving_ui_fixture() -> (u64, u64) {
    let world = ui_reuse_tests::fixture();
    let sprite = ui_reuse_tests::sprite_handle(world);
    let mut store = crate::lock_store();
    let id = store.allocate_handle().unwrap();
    let session = store.session_mut(world).unwrap();
    let owner = session.native.component(sprite).unwrap().object;
    let handle = session
        .native
        .add_component(
            owner,
            ComponentDesc::Body2d(Body2d {
                velocity: Vec2::new(10., 0.),
                gravity_scale: 0.,
                interpolation: Interpolation::Interpolate,
                ..Default::default()
            }),
        )
        .unwrap();
    session.dispatch.components.insert(id, handle);
    (world, id)
}

fn end_interpolation(world: u64, body: u64) {
    use crate::physics::{
        DisunityBody2d, disunity_body_interpolation_write, disunity_body_read, disunity_body_write,
    };
    let mut settings = DisunityBody2d::default();
    assert_eq!(
        unsafe { disunity_body_read(world, body, &mut settings) }.code,
        0
    );
    assert_eq!(disunity_body_interpolation_write(world, body, 0).code, 0);
    settings.enabled = 0;
    assert_eq!(
        unsafe { disunity_body_write(world, body, &settings) }.code,
        0
    );
    advance(world, 1, 50);
}

fn check_settled_frame(edit_ui: bool) {
    use super::ui_reuse_tests::{
        base_request, full_extractions, native_session, prepare_from_base, read_rows, set_text,
    };
    let (world, body) = moving_ui_fixture();
    advance(world, 3, 100);
    let mut request = base_request();
    prepare_from_base(world, &mut request);
    let blended = corners(world);
    let cursor = native_session(world, |w| {
        assert!(w.presentation_interpolates());
        w.feed_cursor()
    });
    end_interpolation(world, body);
    native_session(world, |w| {
        assert!(!w.presentation_interpolates());
        assert_eq!(w.feed_cursor(), cursor);
    });
    if edit_ui {
        set_text(world, "AB");
    }
    let count = full_extractions(world);
    prepare_from_base(world, &mut request);
    assert_eq!(full_extractions(world), count + 1);
    assert_eq!(request.status, if edit_ui { 2 } else { 0 });
    assert_ne!(corners(world), blended);
    let settled = read_rows(world);
    let token = request.token;
    prepare_from_base(world, &mut request);
    assert_eq!((request.status, request.token), (1, token));
    assert_eq!(full_extractions(world), count + 1);
    prepare_from_base(world, &mut base_request());
    assert_eq!(read_rows(world), settled);
    crate::store::destroy_world(&mut crate::lock_store(), world).unwrap();
}

#[test]
fn a_blended_frame_cannot_be_reused_after_interpolation_ends() {
    check_settled_frame(false);
}

#[test]
fn a_ui_edit_cannot_keep_a_blended_world_after_interpolation_ends() {
    check_settled_frame(true);
}
