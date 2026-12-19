use super::*;
use crate::desktop::{Frame, Setup};

fn fixture(objects: Vec<Object>) -> Frame {
    Frame {
        setup: Setup {
            meshes: vec![
                Primitive {
                    kind: Kind::Box,
                    size: [800, 600, 400]
                };
                2
            ],
            materials: vec![material(), material()],
            ..Setup::default()
        },
        objects,
        camera: Camera {
            eye: [0, -3_000, 2_000],
            target: [0, 0, 0],
            fov: 50,
        },
        ..Frame::default()
    }
}

fn material() -> Material {
    Material {
        rgb: 0x80a0c0,
        roughness: 700_000,
        metalness: 100_000,
        emission: 0,
        albedo: None,
        surface: None,
    }
}

fn object(mesh: u32, material: u32, pos: [i32; 3]) -> Object {
    Object {
        mesh,
        material,
        pos,
    }
}

#[test]
fn creates_catalog_entries_without_deduplicating_them() {
    let initial = fixture(vec![object(1, 1, [20, 30, 40])]);
    let host = create(&initial, "catalog test", 640, 480).unwrap();
    let placed = host.object(crate::ObjectId(0)).unwrap();

    assert_eq!(placed.mesh().raw(), 1);
    assert_eq!(placed.material().raw(), 1);
}

#[test]
fn adds_and_removes_objects_with_one_retained_objects_batch() {
    let initial = fixture(vec![object(0, 0, [0, 0, 0])]);
    let added = fixture(vec![
        object(0, 0, [0, 0, 0]),
        object(1, 1, [500, -250, 100]),
    ]);
    let removed = fixture(vec![object(0, 0, [0, 0, 0])]);
    let mut host = create(&initial, "object edit test", 640, 480).unwrap();

    update(&mut host, &initial, &added).unwrap();
    let added_object = host.object(crate::ObjectId(1)).unwrap();
    assert_eq!(
        added_object.transform().position_millimeters,
        [500, -250, 100]
    );
    assert_eq!(added_object.mesh().raw(), 1);
    assert_eq!(added_object.material().raw(), 1);

    update(&mut host, &added, &removed).unwrap();
    assert!(host.object(crate::ObjectId(1)).is_none());
    assert_eq!(host.objects().count(), 1);
}

#[test]
fn rejects_frames_with_missing_catalog_references() {
    let frame = fixture(vec![object(2, 0, [0, 0, 0])]);
    let error = validate(
        &frame,
        frame.setup.meshes.len(),
        frame.setup.materials.len(),
    )
    .unwrap_err();
    assert!(error.contains("references missing mesh"));
}
