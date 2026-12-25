//! A UI-only edit between two `prepare_from_base` calls rebuilds only the UI: the world
//! picture of the last prepared frame is reused, and the exported rows equal a fresh full
//! prepare of the same world.
//!
//! The world is edited on the native session, so the edit reaches the prepare through the world
//! feed only.
use super::*;
#[path = "../../world-simulation/tests/ui_font/mod.rs"]
pub(super) mod test_font;
use worldrunner_world_simulation::{
    ComponentDesc, ObjectDesc, ParentSpace,
    presentation::{Camera, Sprite, SpritePlacement, SpriteRenderer},
    ui::{Canvas, CanvasGroup, CanvasMode, CanvasRenderer, RectTransform, TextRun},
};

/// How many times this world's prepares ran the full extraction.
pub(super) fn full_extractions(world: u64) -> u64 {
    crate::lock_store().session(world).unwrap().full_extractions
}

fn reset_full_extractions(world: u64) {
    crate::lock_store()
        .session_mut(world)
        .unwrap()
        .full_extractions = 0;
}

/// A world with one screen camera, one world sprite and one text, rect and canvas group
/// under a screen-space overlay canvas.
pub(super) fn fixture() -> u64 {
    let mut store = crate::lock_store();
    let world = crate::store::create_world(&mut store).unwrap();
    {
        let session = store.session_mut(world).unwrap();
        let camera = session.native.create_object(ObjectDesc::default()).unwrap();
        session
            .native
            .add_component(
                camera,
                ComponentDesc::Camera(Camera {
                    background: [0.1, 0.2, 0.3, 0.25],
                    ..Default::default()
                }),
            )
            .unwrap();
        let sprite_owner = session.native.create_object(ObjectDesc::default()).unwrap();
        session
            .native
            .add_component(
                sprite_owner,
                ComponentDesc::Sprite(SpriteRenderer {
                    sprite: Some(
                        Sprite {
                            identity: 0,
                            texture: 21,
                            rect: [0., 0., 2., 2.],
                            pivot: [0.5, 0.5],
                            pixels_per_unit: 1.,
                            texture_size: [2, 2],
                            placement: SpritePlacement::FullRect,
                        }
                        .register()
                        .unwrap(),
                    ),
                    color: [0.2, 0.4, 0.6, 0.5],
                    ..Default::default()
                }),
            )
            .unwrap();
        let canvas = session.native.create_object(ObjectDesc::default()).unwrap();
        session
            .native
            .add_component(
                canvas,
                ComponentDesc::RectTransform(RectTransform::default()),
            )
            .unwrap();
        session
            .native
            .add_component(
                canvas,
                ComponentDesc::Canvas(Canvas {
                    mode: CanvasMode::ScreenSpaceOverlay,
                    ..Default::default()
                }),
            )
            .unwrap();
        let text_owner = session.native.create_object(ObjectDesc::default()).unwrap();
        session
            .native
            .set_parent(text_owner, Some(canvas), ParentSpace::KeepLocal)
            .unwrap();
        session
            .native
            .add_component(
                text_owner,
                ComponentDesc::RectTransform(RectTransform::default()),
            )
            .unwrap();
        let font = session
            .fonts
            .register(test_font::font())
            .expect("the test font registers");
        session.font_ids.insert(1, font);
        session
            .native
            .add_component(text_owner, ComponentDesc::Text(TextRun::new(font)))
            .unwrap();
        session
            .native
            .add_component(
                text_owner,
                ComponentDesc::CanvasRenderer(CanvasRenderer::default()),
            )
            .unwrap();
        session
            .native
            .add_component(
                text_owner,
                ComponentDesc::CanvasGroup(CanvasGroup::default()),
            )
            .unwrap();
    }
    world
}

/// The stamp header of the last prepared frame, which `prepare_from_base` copies out.
fn read_header(world: u64) -> Header {
    let store = crate::lock_store();
    let stamp = store.session(world).unwrap().prepared_stamp.as_ref();
    header_of(&stamp.expect("the world has a prepared frame").header)
}

pub(super) fn prepare_from_base(
    world: u64,
    request: &mut DisunityPrepareFromBase,
) -> DisunityPresentation {
    let mut header = DisunityPresentation::default();
    let result = unsafe { disunity_presentation_prepare_from_base(world, request, &mut header) };
    if result.code != 0 {
        panic!(
            "prepare_from_base failed: {}",
            crate::store::last_error(world).unwrap().unwrap_or_default()
        );
    }
    header
}

pub(super) fn base_request() -> DisunityPrepareFromBase {
    DisunityPrepareFromBase {
        revision: 1,
        viewport_width: 80,
        viewport_height: 40,
        glyph_floor: 18,
        ..Default::default()
    }
}

/// One exported frame: its header fields and every quad and coverage row of the last
/// prepared frame.
#[derive(Debug, PartialEq)]
pub(super) struct Exported {
    header: Header,
    quads: Vec<Quad>,
    coverage: Vec<(u64, u32, u32, u32)>,
}

#[derive(Debug, PartialEq)]
struct Header {
    present: u32,
    quads: u32,
    textures: u32,
    mesh_objects: u32,
    width: u32,
    height: u32,
    lens: u32,
    camera: [f64; 12],
    half_height: f64,
    near: f64,
    far: f64,
    vertical_fov: f64,
    clear: [f64; 4],
}

#[derive(Debug, PartialEq)]
struct Quad {
    texture: u64,
    textured: u32,
    overlay: u32,
    lighting: u32,
    sorting_layer: i32,
    sorting_order: i32,
    corners: [[f32; 3]; 4],
    uv_rect: [f32; 4],
    color: [f32; 4],
}

fn header_of(header: &DisunityPresentation) -> Header {
    Header {
        present: header.present,
        quads: header.quads,
        textures: header.textures,
        mesh_objects: header.mesh_objects,
        width: header.width,
        height: header.height,
        lens: header.lens,
        camera: [
            header.eye_x,
            header.eye_y,
            header.eye_z,
            header.forward_x,
            header.forward_y,
            header.forward_z,
            header.up_x,
            header.up_y,
            header.up_z,
            header.half_height,
            header.near,
            header.far,
        ],
        half_height: header.half_height,
        near: header.near,
        far: header.far,
        vertical_fov: header.vertical_fov,
        clear: [header.r, header.g, header.b, header.a],
    }
}

fn quad_of(quad: &DisunityQuad) -> Quad {
    Quad {
        texture: quad.texture,
        textured: quad.textured,
        overlay: quad.overlay,
        lighting: quad.lighting,
        sorting_layer: quad.sorting_layer,
        sorting_order: quad.sorting_order,
        corners: [
            [quad.p0_x, quad.p0_y, quad.p0_z],
            [quad.p1_x, quad.p1_y, quad.p1_z],
            [quad.p2_x, quad.p2_y, quad.p2_z],
            [quad.p3_x, quad.p3_y, quad.p3_z],
        ],
        uv_rect: [quad.u0, quad.v0, quad.u1, quad.v1],
        color: [quad.r, quad.g, quad.b, quad.a],
    }
}

/// The header and every exported row of the last prepared frame, read without
/// re-extracting.
pub(super) fn read_rows(world: u64) -> Exported {
    let header = read_header(world);
    let mut quads = Vec::new();
    for index in 0..header.quads {
        let mut quad = DisunityQuad::default();
        assert_eq!(
            unsafe { disunity_presentation_quad(world, index, &mut quad) }.code,
            0
        );
        quads.push(quad_of(&quad));
    }
    let mut coverage = Vec::new();
    for index in 0..header.textures {
        let mut row = DisunityCoverage::default();
        assert_eq!(
            unsafe {
                disunity_presentation_coverage(world, index, &mut row, std::ptr::null_mut(), 0)
            }
            .code,
            0
        );
        coverage.push((row.identity, row.width, row.height, row.length));
    }
    Exported {
        header,
        quads,
        coverage,
    }
}

pub(super) fn native_session<T>(
    world: u64,
    edit: impl FnOnce(&mut worldrunner_world_simulation::World) -> T,
) -> T {
    let mut store = crate::lock_store();
    let session = store.session_mut(world).unwrap();
    edit(&mut session.native)
}

fn text_handle(world: u64) -> worldrunner_world_simulation::ComponentHandle {
    native_session(world, |native| {
        native
            .published_components()
            .find_map(|component| match &component.desc {
                ComponentDesc::Text(_) => Some(component.handle),
                _ => None,
            })
            .expect("the fixture added a text")
    })
}

pub(super) fn sprite_handle(world: u64) -> worldrunner_world_simulation::ComponentHandle {
    native_session(world, |native| {
        native
            .published_components()
            .find_map(|component| match &component.desc {
                ComponentDesc::Sprite(_) => Some(component.handle),
                _ => None,
            })
            .expect("the fixture added a sprite")
    })
}

fn font_of(world: u64) -> worldrunner_world_simulation::FontId {
    let store = crate::lock_store();
    store
        .session(world)
        .unwrap()
        .font_ids
        .values()
        .copied()
        .next()
        .expect("the fixture registered a font")
}

pub(super) fn set_text(world: u64, content: &str) {
    let (handle, font) = (text_handle(world), font_of(world));
    native_session(world, |native| {
        native
            .set_component(
                handle,
                ComponentDesc::Text(TextRun {
                    text: content.into(),
                    ..TextRun::new(font)
                }),
            )
            .unwrap()
    });
}

fn recolor_sprite(world: u64, color: [f32; 4]) {
    let handle = sprite_handle(world);
    native_session(world, |native| {
        let ComponentDesc::Sprite(renderer) = &native.component(handle).unwrap().desc else {
            unreachable!("the fixture added a sprite");
        };
        native
            .set_component(
                handle,
                ComponentDesc::Sprite(SpriteRenderer {
                    color,
                    ..renderer.clone()
                }),
            )
            .unwrap()
    });
}

fn swap_sprite_texture(world: u64, texture: u64) {
    let handle = sprite_handle(world);
    native_session(world, |native| {
        let ComponentDesc::Sprite(renderer) = &native.component(handle).unwrap().desc else {
            unreachable!("the fixture added a sprite");
        };
        let sprite = Sprite {
            texture,
            ..renderer.sprite.expect("the fixture set a sprite")
        };
        native
            .set_component(
                handle,
                ComponentDesc::Sprite(SpriteRenderer {
                    sprite: Some(sprite),
                    ..renderer.clone()
                }),
            )
            .unwrap()
    });
}

#[test]
fn a_group_change_after_first_frame_takes_full_extraction() {
    let world = fixture();
    native_session(world, |native| {
        let owner = native
            .published_components()
            .find_map(|component| {
                matches!(component.desc, ComponentDesc::Sprite(_)).then_some(component.object)
            })
            .unwrap();
        native
            .add_component(
                owner,
                ComponentDesc::SortingGroup(worldrunner_world_simulation::SortingGroup::default()),
            )
            .unwrap();
    });
    reset_full_extractions(world);
    let mut request = base_request();
    prepare_from_base(world, &mut request);
    let first_token = request.token;
    read_rows(world);

    native_session(world, |native| {
        let group = native
            .published_components()
            .find_map(|component| match component.desc {
                ComponentDesc::SortingGroup(group) => Some((component.handle, group)),
                _ => None,
            })
            .unwrap();
        native
            .set_component(
                group.0,
                ComponentDesc::SortingGroup(worldrunner_world_simulation::SortingGroup {
                    sorting_order: 7,
                    ..group.1
                }),
            )
            .unwrap();
    });
    let prior_extractions = full_extractions(world);
    prepare_from_base(world, &mut request);
    read_rows(world);
    assert_eq!(request.status, 2, "the group change reports a new frame");
    assert_ne!(
        request.token, first_token,
        "the stored frame token is replaced"
    );
    assert_eq!(full_extractions(world), prior_extractions + 1);
    crate::store::destroy_world(&mut crate::lock_store(), world).unwrap();
}

#[test]
fn a_ui_only_edit_rebuilds_only_the_ui() {
    let world = fixture();
    reset_full_extractions(world);
    let mut request = base_request();
    prepare_from_base(world, &mut request);
    let base_token = request.token;
    let base_rows = read_rows(world);

    set_text(world, "AB");
    let base_count = full_extractions(world);
    prepare_from_base(world, &mut request);
    let rebuilt_rows = read_rows(world);
    assert_eq!(request.status, 2, "the UI edit reports changed rows");
    assert_ne!(request.token, base_token, "a new token is issued");
    assert_eq!(
        full_extractions(world),
        base_count,
        "a UI-only edit does not run the full extraction"
    );
    assert_ne!(rebuilt_rows, base_rows, "the new text changes the frame");

    reset_full_extractions(world);
    let mut fresh = base_request();
    fresh.token = 0;
    prepare_from_base(world, &mut fresh);
    assert_eq!(
        full_extractions(world),
        1,
        "a fresh base runs the full path"
    );
    assert_eq!(
        rebuilt_rows,
        read_rows(world),
        "every exported row equals a fresh full prepare"
    );
    crate::store::destroy_world(&mut crate::lock_store(), world).unwrap();
}

fn group_sprite_members(
    native: &mut worldrunner_world_simulation::World,
    sprite_object: worldrunner_world_simulation::ObjectHandle,
    sprite_handle: worldrunner_world_simulation::ComponentHandle,
    sprite: SpriteRenderer,
) -> worldrunner_world_simulation::ObjectHandle {
    let group = native.create_object(ObjectDesc::default()).unwrap();
    native
        .add_component(
            group,
            ComponentDesc::SortingGroup(worldrunner_world_simulation::SortingGroup::default()),
        )
        .unwrap();
    native
        .set_parent(sprite_object, Some(group), ParentSpace::KeepLocal)
        .unwrap();
    native
        .set_component(
            sprite_handle,
            ComponentDesc::Sprite(SpriteRenderer {
                sorting_order: 0,
                color: [1., 0., 0., 1.],
                ..sprite.clone()
            }),
        )
        .unwrap();
    let second = native.create_object(ObjectDesc::default()).unwrap();
    native
        .set_parent(second, Some(group), ParentSpace::KeepLocal)
        .unwrap();
    native
        .add_component(
            second,
            ComponentDesc::Sprite(SpriteRenderer {
                sorting_order: 10,
                color: [0., 1., 0., 1.],
                ..sprite
            }),
        )
        .unwrap();
    group
}

fn group_world_sprites_and_canvas(world: u64) {
    native_session(world, |native| {
        let (sprite_object, sprite_handle, sprite) = native
            .published_components()
            .find_map(|component| match &component.desc {
                ComponentDesc::Sprite(sprite) => {
                    Some((component.object, component.handle, sprite.clone()))
                }
                _ => None,
            })
            .unwrap();
        let (canvas_object, canvas_handle, canvas) = native
            .published_components()
            .find_map(|component| match &component.desc {
                ComponentDesc::Canvas(canvas) => {
                    Some((component.object, component.handle, *canvas))
                }
                _ => None,
            })
            .unwrap();
        let group = group_sprite_members(native, sprite_object, sprite_handle, sprite);
        native
            .set_component(
                canvas_handle,
                ComponentDesc::Canvas(Canvas {
                    mode: CanvasMode::WorldSpace,
                    sorting_order: 5,
                    ..canvas
                }),
            )
            .unwrap();
        native
            .set_parent(canvas_object, Some(group), ParentSpace::KeepLocal)
            .unwrap();
    });
}

#[test]
fn ui_only_rebuild_keeps_world_text_between_grouped_sprite_orders() {
    let world = fixture();
    group_world_sprites_and_canvas(world);
    set_text(world, "A");
    let mut request = base_request();
    prepare_from_base(world, &mut request);
    set_text(world, "AB");
    let base_count = full_extractions(world);
    prepare_from_base(world, &mut request);
    let rebuilt = read_rows(world);
    assert_eq!(
        full_extractions(world),
        base_count,
        "text edit stays UI-only"
    );
    let red = rebuilt
        .quads
        .iter()
        .position(|quad| quad.color == [1., 0., 0., 1.])
        .unwrap();
    let green = rebuilt
        .quads
        .iter()
        .position(|quad| quad.color == [0., 1., 0., 1.])
        .unwrap();
    let text = rebuilt
        .quads
        .iter()
        .position(|quad| quad.overlay == 0 && quad.sorting_order == 5)
        .unwrap();
    assert!(red < text && text < green);
    let mut fresh = base_request();
    fresh.token = 0;
    prepare_from_base(world, &mut fresh);
    assert_eq!(rebuilt, read_rows(world));
    crate::store::destroy_world(&mut crate::lock_store(), world).unwrap();
}

#[test]
fn a_world_sprite_edit_takes_the_full_path() {
    let world = fixture();
    reset_full_extractions(world);
    let mut request = base_request();
    prepare_from_base(world, &mut request);
    let base_rows = read_rows(world);
    assert_eq!(
        full_extractions(world),
        1,
        "the first prepare runs the full path"
    );

    recolor_sprite(world, [0.9, 0.1, 0.2, 1.0]);
    let base_count = full_extractions(world);
    prepare_from_base(world, &mut request);
    let rebuilt_rows = read_rows(world);
    assert_eq!(request.status, 2);
    assert_eq!(
        full_extractions(world),
        base_count + 1,
        "a world sprite edit runs the full extraction"
    );
    assert_ne!(rebuilt_rows, base_rows, "the recoloured frame changes");

    let mut fresh = base_request();
    fresh.token = 0;
    prepare_from_base(world, &mut fresh);
    assert_eq!(
        rebuilt_rows,
        read_rows(world),
        "the full-rebuilt frame equals a fresh full prepare"
    );
    crate::store::destroy_world(&mut crate::lock_store(), world).unwrap();
}

#[test]
fn a_ui_plus_sprite_edit_takes_the_full_path() {
    let world = fixture();
    reset_full_extractions(world);
    let mut request = base_request();
    prepare_from_base(world, &mut request);
    read_rows(world);
    assert_eq!(
        full_extractions(world),
        1,
        "the first prepare runs the full path"
    );

    set_text(world, "AB");
    swap_sprite_texture(world, 22);
    let base_count = full_extractions(world);
    prepare_from_base(world, &mut request);
    let rebuilt_rows = read_rows(world);
    assert_eq!(request.status, 2);
    assert_eq!(
        full_extractions(world),
        base_count + 1,
        "a mixed batch runs the full extraction"
    );

    let mut fresh = base_request();
    fresh.token = 0;
    prepare_from_base(world, &mut fresh);
    assert_eq!(
        rebuilt_rows,
        read_rows(world),
        "the full-rebuilt frame equals a fresh full prepare"
    );
    crate::store::destroy_world(&mut crate::lock_store(), world).unwrap();
}

/// Puts the fixture's canvas in the world and its sprite above the canvas, so the text quads
/// sort between world quads instead of after them.
fn move_canvas_into_world_below_the_sprite(world: u64) {
    native_session(world, |native| {
        let canvas = native
            .published_components()
            .find_map(|component| match &component.desc {
                ComponentDesc::Canvas(canvas) => Some((component.handle, *canvas)),
                _ => None,
            })
            .expect("the fixture added a canvas");
        native
            .set_component(
                canvas.0,
                ComponentDesc::Canvas(Canvas {
                    mode: CanvasMode::WorldSpace,
                    sorting_order: 0,
                    ..canvas.1
                }),
            )
            .unwrap();
    });
    let handle = sprite_handle(world);
    native_session(world, |native| {
        let ComponentDesc::Sprite(renderer) = &native.component(handle).unwrap().desc else {
            unreachable!("the fixture added a sprite");
        };
        native
            .set_component(
                handle,
                ComponentDesc::Sprite(SpriteRenderer {
                    sorting_order: 5,
                    ..renderer.clone()
                }),
            )
            .unwrap()
    });
}

#[test]
fn a_ui_only_edit_keeps_world_space_canvas_quads_in_order_with_world_quads() {
    let world = fixture();
    move_canvas_into_world_below_the_sprite(world);
    set_text(world, "A");
    let mut request = base_request();
    prepare_from_base(world, &mut request);
    let base_rows = read_rows(world);
    assert!(
        base_rows
            .quads
            .iter()
            .any(|quad| quad.overlay == 0 && quad.textured == 1)
            && base_rows.quads.len() > 1,
        "the world-space text draws with the sprite"
    );

    set_text(world, "AB");
    let base_count = full_extractions(world);
    prepare_from_base(world, &mut request);
    let rebuilt_rows = read_rows(world);
    assert_eq!(
        full_extractions(world),
        base_count,
        "a text edit is a UI-only rebuild"
    );
    assert_ne!(rebuilt_rows, base_rows, "the new text changes the frame");

    let mut fresh = base_request();
    fresh.token = 0;
    prepare_from_base(world, &mut fresh);
    assert_eq!(
        rebuilt_rows,
        read_rows(world),
        "every exported row equals a fresh full prepare"
    );
    crate::store::destroy_world(&mut crate::lock_store(), world).unwrap();
}
