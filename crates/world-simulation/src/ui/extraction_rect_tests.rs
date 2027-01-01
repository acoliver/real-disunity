//! Rows after a rectangle change: only objects whose rectangle changed are rebuilt, and the
//! retained output equals the full walk.
use super::patch_tests::{drawn_leaf, game_materials, masked, new_root, text_leaf, text_row};
use super::*;
use std::cell::Cell;

thread_local! {
    static ROW_COMPONENTS: Cell<usize> = const { Cell::new(0) };
}

/// Counts one component whose rows are built. Kept apart from `Work`, whose users compare whole maps.
pub(in crate::ui) fn count_row_component() {
    ROW_COMPONENTS.set(ROW_COMPONENTS.get() + 1);
}

fn move_rect(f: &mut Fixture, x: f32) {
    let desc = RectTransform {
        anchored_position: glam::Vec2::new(x, 0.),
        ..rect()
    };
    f.world
        .set_component(f.rect, ComponentDesc::RectTransform(desc))
        .unwrap();
}

fn subtree_components(f: &Fixture, root: ObjectHandle) -> usize {
    let objects = f.world.subtree(root).unwrap();
    f.world.owned_components(&objects).len()
}

/// Fails before the change: the move rebuilds the rows of the whole canvas.
#[test]
fn moving_one_leaf_rebuilds_only_its_row_components() {
    let mut f = fixture();
    equal(&mut f, SIZE);
    let own = f.world.owned_components(&[f.leaf]).len();
    assert!(own < subtree_components(&f, f.roots[0]));
    ROW_COMPONENTS.take();
    move_rect(&mut f, 7.);
    prepare(&mut f.world, &f.fonts, SIZE).unwrap();
    let built = ROW_COMPONENTS.take();
    equal(&mut f, SIZE);
    assert_eq!(built, own);
}

/// Guard: a changed root rectangle moves every clip measured in it, so every row is rebuilt.
#[test]
fn scaling_the_root_canvas_rebuilds_every_row_of_the_partition() {
    let mut f = fixture();
    equal(&mut f, SIZE);
    let all = subtree_components(&f, f.roots[0]);
    ROW_COMPONENTS.take();
    let desc = Canvas {
        scale: CanvasScale::Constant(2.),
        ..overlay()
    };
    f.world
        .set_component(f.canvases[0], ComponentDesc::Canvas(desc))
        .unwrap();
    prepare(&mut f.world, &f.fonts, SIZE).unwrap();
    let built = ROW_COMPONENTS.take();
    equal(&mut f, SIZE);
    assert_eq!(built, all);
}

/// Moves `object` by its local transform and, when it has a rectangle, by its anchored position:
/// under a rectangle parent the layout ignores the local x and y.
fn move_object(f: &mut Fixture, object: ObjectHandle, x: f32) {
    let found = f
        .world
        .owned_components(&[object])
        .into_iter()
        .find_map(|handle| match f.world.component(handle).unwrap().desc {
            ComponentDesc::RectTransform(rect) => Some((handle, rect)),
            _ => None,
        });
    if let Some((handle, rect)) = found {
        let desc = RectTransform {
            anchored_position: glam::Vec2::new(x, 3.),
            ..rect
        };
        f.world
            .set_component(handle, ComponentDesc::RectTransform(desc))
            .unwrap();
    }
    f.world
        .set_local_transform(
            object,
            crate::LocalTransform {
                translation: glam::Vec3::new(x, 3., 0.),
                ..Default::default()
            },
        )
        .unwrap();
}

fn resolved(f: &Fixture, object: ObjectHandle) -> Option<RectLayout> {
    let layout = f
        .world
        .ui_layout(SIZE.into(), &UiLayoutRules::default())
        .unwrap();
    layout.rect(object).cloned()
}

/// Moves `object` and checks that its laid-out rectangle moved, so that the guard tests a move.
fn move_resolved(f: &mut Fixture, object: ObjectHandle, x: f32) {
    let before = resolved(f, object);
    move_object(f, object, x);
    assert!(before != resolved(f, object), "{object:?} did not move");
}

/// Guard, expected to pass before and after: every kind of move and resize equals the full walk.
#[test]
fn moves_and_resizes_match_the_full_walk() {
    let mut f = fixture();
    equal(&mut f, SIZE);
    for object in [f.leaf, f.branches[0], f.branches[1]] {
        for x in [5., -11.] {
            move_resolved(&mut f, object, x);
            equal(&mut f, SIZE);
        }
    }
    // An overlay canvas fills the screen wherever it or its parent is.
    for object in [f.roots[0], f.outer] {
        for x in [5., -11.] {
            move_object(&mut f, object, x);
            equal(&mut f, SIZE);
        }
    }
    for size in [40., 0., 96.] {
        let desc = RectTransform {
            size_delta: glam::Vec2::splat(size),
            ..rect()
        };
        f.world
            .set_component(f.rect, ComponentDesc::RectTransform(desc))
            .unwrap();
        equal(&mut f, SIZE);
    }
}

/// Guard: a move while inactive shows once the object is active again, and a move together with
/// a hierarchy or text change in one update is not lost.
#[test]
fn moves_combined_with_other_changes_match_the_full_walk() {
    let mut f = fixture();
    equal(&mut f, SIZE);
    f.world.set_active(f.leaf, false).unwrap();
    let leaf = f.leaf;
    move_object(&mut f, leaf, 9.);
    equal(&mut f, SIZE);
    f.world.set_active(f.leaf, true).unwrap();
    equal(&mut f, SIZE);
    let leaf = f.leaf;
    move_object(&mut f, leaf, -4.);
    f.world
        .set_parent(f.leaf, Some(f.branches[1]), ParentSpace::KeepLocal)
        .unwrap();
    equal(&mut f, SIZE);
    let leaf = f.leaf;
    move_object(&mut f, leaf, 13.);
    let mut run = TextRun::new(f.font);
    run.text = "BBB".into();
    f.world
        .set_component(f.text, ComponentDesc::Text(run))
        .unwrap();
    equal(&mut f, SIZE);
}

/// Guard: moving a mask, its child or the canvas the clip rectangles are measured in keeps the
/// push, child and pop rows and their clips equal to the full walk.
#[test]
fn moves_under_a_clipped_mask_match_the_full_walk() {
    let mut f = fixture();
    let [push, pop, child] = game_materials(&mut f);
    let root = new_root(&mut f);
    let clipped = |renderer: CanvasRenderer| CanvasRenderer {
        clip_rect: Some([-20., -20., 35., 35.]),
        ..renderer
    };
    let (mask, _) = drawn_leaf(&mut f, root, clipped(masked(push, Some(pop))));
    let (inner, _) = drawn_leaf(&mut f, mask, clipped(masked(child, None)));
    equal(&mut f, SIZE);
    for x in [6., -14.] {
        for object in [inner, mask] {
            move_resolved(&mut f, object, x);
            equal(&mut f, SIZE);
        }
        move_object(&mut f, root, x);
        equal(&mut f, SIZE);
    }
}

/// Guard: moves under a camera canvas and a world-space canvas, and of the camera itself.
#[test]
fn moves_under_camera_and_world_canvases_match_the_full_walk() {
    let mut f = fixture();
    let camera = f.camera;
    let camera_object = f.world.component(camera).unwrap().object;
    let modes = [
        CanvasMode::ScreenSpaceCamera {
            camera,
            orthographic_size: 0.,
            plane_distance: 2.,
        },
        CanvasMode::WorldSpace,
    ];
    for mode in modes {
        f.world
            .set_component(
                f.canvases[0],
                ComponentDesc::Canvas(Canvas { mode, ..overlay() }),
            )
            .unwrap();
        equal(&mut f, SIZE);
        for x in [4., -8.] {
            for object in [f.leaf, f.branches[0]] {
                move_resolved(&mut f, object, x);
                equal(&mut f, SIZE);
            }
            for object in [f.roots[0], camera_object] {
                move_object(&mut f, object, x);
                equal(&mut f, SIZE);
            }
        }
    }
}

/// Guard: `pixel_perfect` moves text without changing any rectangle, so a comparison of rectangles
/// alone would keep stale text rows. The fractional move makes the snap visible.
#[test]
fn pixel_perfect_changes_match_the_full_walk() {
    let mut f = fixture();
    let leaf = f.leaf;
    move_object(&mut f, leaf, 7.3);
    equal(&mut f, SIZE);
    for pixel_perfect in [true, false] {
        let before = prepare(&mut f.world, &f.fonts, SIZE).unwrap();
        f.world
            .set_component(
                f.canvases[0],
                ComponentDesc::Canvas(Canvas {
                    pixel_perfect,
                    ..overlay()
                }),
            )
            .unwrap();
        equal(&mut f, SIZE);
        let after = prepare(&mut f.world, &f.fonts, SIZE).unwrap();
        assert_ne!(
            text_row(&before, leaf).quads,
            text_row(&after, leaf).quads,
            "the snap moved no glyph, so this guard checks nothing"
        );
    }
}

/// Guard: one leaf moves while another leaf's text changes. The text edit waits in the partition's
/// object list, which a layout refresh must not discard.
#[test]
fn a_move_keeps_another_objects_text_edit() {
    let mut f = fixture();
    let root = f.roots[0];
    let (_, text) = text_leaf(&mut f, Some(root), "AAA");
    equal(&mut f, SIZE);
    for (x, value) in [(7., "BBB"), (-5., "AB")] {
        let mut run = TextRun::new(f.font);
        run.text = value.into();
        f.world
            .set_component(text, ComponentDesc::Text(run))
            .unwrap();
        move_rect(&mut f, x);
        equal(&mut f, SIZE);
    }
}

/// Guard: a new viewport changes every clip, also when a leaf moves in the same update.
#[test]
fn a_move_with_a_new_viewport_matches_the_full_walk() {
    let mut f = fixture();
    equal(&mut f, SIZE);
    move_rect(&mut f, 7.);
    equal(&mut f, [800, 600]);
    move_rect(&mut f, -5.);
    equal(&mut f, SIZE);
}

/// Guard: a new font book affects every text, also when only a textless object moves in the same
/// update. The new book lacks the font, so a kept text row would hide the full walk's error.
#[test]
fn a_move_with_a_new_font_book_matches_the_full_walk() {
    let mut f = fixture();
    let root = f.roots[0];
    let (moved, _) = drawn_leaf(&mut f, root, renderer(mesh(false)));
    equal(&mut f, SIZE);
    f.fonts = FontBook::new(UiLimits::default()).unwrap();
    move_object(&mut f, moved, 7.);
    assert!(full(&f.world, &f.fonts, SIZE).is_err());
    equal(&mut f, SIZE);
}

/// Guard: a new culling mask affects every row of a world canvas, also when one object moves in
/// the same update. A world canvas does not depend on the camera, so only the mask marks it.
#[test]
fn a_move_with_a_new_culling_mask_matches_the_full_walk() {
    let mut f = fixture();
    let root = f.roots[0];
    let (moved, _) = drawn_leaf(&mut f, root, renderer(mesh(false)));
    let desc = Canvas {
        mode: CanvasMode::WorldSpace,
        ..overlay()
    };
    f.world
        .set_component(f.canvases[0], ComponentDesc::Canvas(desc))
        .unwrap();
    equal(&mut f, SIZE);
    for (x, culling_mask) in [(7., 0), (-5., u32::MAX)] {
        let camera = Camera {
            culling_mask,
            ..Default::default()
        };
        f.world
            .set_component(f.camera, ComponentDesc::Camera(camera))
            .unwrap();
        move_object(&mut f, moved, x);
        equal(&mut f, SIZE);
    }
}

/// One renderer's clip rectangle changes while another leaf moves. The layout refresh keeps the
/// partition's clips, so it must take the edited one from the waiting object list.
#[test]
fn a_move_keeps_another_objects_clip_edit() {
    let mut f = fixture();
    let root = f.roots[0];
    let (_, drawn) = drawn_leaf(&mut f, root, renderer(mesh(false)));
    equal(&mut f, SIZE);
    for (x, clip) in [(7., [-5., -6., 11., 12.]), (-5., [-20., -20., 35., 35.])] {
        let edited = CanvasRenderer {
            clip_rect: Some(clip),
            ..renderer(mesh(false))
        };
        f.world
            .set_component(drawn, ComponentDesc::CanvasRenderer(edited))
            .unwrap();
        move_rect(&mut f, x);
        equal(&mut f, SIZE);
    }
}

/// Text without a rectangle is an error only while its canvas's camera is visible. Removing the
/// camera changes no rectangle, so a comparison of rectangles alone would keep the error.
#[test]
fn removing_a_camera_clears_the_missing_layout_error() {
    let mut f = fixture();
    let camera_object = f.world.create_object(ObjectDesc::default()).unwrap();
    let camera = f
        .world
        .add_component(camera_object, ComponentDesc::Camera(Camera::default()))
        .unwrap();
    let (root, _) = object(&mut f.world, None);
    let mode = CanvasMode::ScreenSpaceCamera {
        camera,
        orthographic_size: 5.,
        plane_distance: 2.,
    };
    let canvas = f
        .world
        .add_component(root, ComponentDesc::Canvas(Canvas { mode, ..overlay() }))
        .unwrap();
    let child = f.world.create_object(ObjectDesc::default()).unwrap();
    f.world
        .set_parent(child, Some(root), ParentSpace::KeepLocal)
        .unwrap();
    let mut run = TextRun::new(f.font);
    run.text = "AAA".into();
    f.world
        .add_component(child, ComponentDesc::Text(run))
        .unwrap();
    equal(&mut f, SIZE);
    f.world.destroy_component(canvas).unwrap();
    equal(&mut f, SIZE);
    assert!(prepare(&mut f.world, &f.fonts, SIZE).is_err());
    f.world.destroy_component(camera).unwrap();
    equal(&mut f, SIZE);
    assert!(prepare(&mut f.world, &f.fonts, SIZE).is_ok());
}
