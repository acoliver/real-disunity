use super::*;
use crate::{Frame, Shape};
use worldrunner::scene::viewer::ObjectId;

fn shape(kind: i32, pos: [i32; 3], size: [i32; 3], rgb: u32, finish: i32) -> Shape {
    Shape {
        kind,
        pos,
        size,
        rgb,
        finish,
    }
}

fn frame(objects: Vec<Shape>, camera: [i32; 4]) -> Frame {
    Frame {
        objects,
        ui: Vec::new(),
        camera,
    }
}

#[test]
fn creates_a_retained_scene_with_primitive_resources_and_the_initial_layout() {
    let initial = frame(
        vec![
            shape(0, [-3_000, 0, 300], [1_200, 700, 600], 0xc9653b, 1),
            shape(1, [0, 0, 500], [500, 500, 500], 0x36a5a0, 3),
            shape(2, [3_000, 0, 250], [700, 700, 500], 0xd5a84c, 2),
            shape(3, [0, 2_000, 200], [1_000, 700, 400], 0xe7dfcf, 0),
        ],
        [-11_000, 15_500, 0, 44],
    );

    let host = create(&initial, "scene test", 960, 540).unwrap();

    assert_eq!(host.objects().count(), initial.objects.len());
    for (index, expected) in initial.objects.iter().enumerate() {
        let object = host.object(ObjectId(index as u64)).unwrap();
        assert_eq!(
            object.transform().position_millimeters,
            expected.pos.map(i64::from)
        );
    }
    assert_eq!(host.options().size, [960, 540]);
    assert_eq!(host.options().pose.eye_millimeters, [0, -11_000, 15_500]);
}

#[test]
fn applies_only_retained_position_and_camera_edits() {
    let before = frame(
        vec![shape(3, [-2_000, 0, 300], [900, 500, 400], 0xe2d5bd, 3)],
        [-11_000, 15_500, 0, 44],
    );
    let after = frame(
        vec![shape(3, [1_250, -700, 500], [900, 500, 400], 0xe2d5bd, 3)],
        [-13_000, 17_000, 250, 48],
    );
    let mut host = create(&before, "scene test", 960, 540).unwrap();
    let original = host.object(ObjectId(0)).unwrap();

    update(&mut host, &before, &after).unwrap();

    let moved = host.object(ObjectId(0)).unwrap();
    assert_eq!(moved.transform().position_millimeters, [1_250, -700, 500]);
    assert_eq!(moved.mesh(), original.mesh());
    assert_eq!(moved.material(), original.material());
    assert_eq!(host.options().pose.eye_millimeters, [0, -13_000, 17_000]);
    assert_eq!(host.options().pose.target_millimeters, [0, 0, 250]);
    assert_eq!(host.options().camera.vertical_fov_millidegrees, 48_000);
}

#[test]
fn rejects_changes_to_the_fixed_object_layout_without_partial_edits() {
    let before = frame(
        vec![shape(0, [0, 0, 500], [500, 500, 500], 0x9e5636, 1)],
        [-11_000, 15_500, 0, 44],
    );
    let resized = frame(Vec::new(), [-11_000, 15_500, 0, 44]);
    let mut host = create(&before, "scene test", 960, 540).unwrap();

    assert!(update(&mut host, &before, &resized).is_err());
    assert_eq!(
        host.object(ObjectId(0))
            .unwrap()
            .transform()
            .position_millimeters,
        [0, 0, 500]
    );

    let changed = frame(
        vec![shape(0, [2_000, 0, 500], [500, 500, 500], 0x9e5637, 1)],
        [-11_000, 15_500, 0, 44],
    );
    assert!(update(&mut host, &before, &changed).is_err());
    assert_eq!(
        host.object(ObjectId(0))
            .unwrap()
            .transform()
            .position_millimeters,
        [0, 0, 500]
    );
}

#[test]
fn rejects_unknown_primitives_and_nonpositive_extents() {
    let unknown = frame(
        vec![shape(8, [0, 0, 0], [1_000; 3], 0xffffff, 0)],
        [-11_000, 15_500, 0, 44],
    );
    let collapsed = frame(
        vec![shape(0, [0, 0, 0], [1_000, 0, 1_000], 0xffffff, 0)],
        [-11_000, 15_500, 0, 44],
    );

    assert!(create(&unknown, "scene test", 960, 540).is_err());
    assert!(create(&collapsed, "scene test", 960, 540).is_err());
}
