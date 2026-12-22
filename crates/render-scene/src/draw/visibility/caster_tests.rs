use super::tests::{mesh, scene, transform};

#[test]
fn cascade_candidates_skip_per_instance_spatial_tests_and_camera_does_not() {
    let source = scene();
    let mut instances = Instances::new(&source);
    let meshes = [MeshSelection::new(&mesh())];
    let object = SceneObject::new(
        transform([0, 0, -3_000]),
        MeshHandle::from_raw(0),
        MaterialHandle::from_raw(0),
    );
    instances.add(object, true).unwrap();
    let matrix = caster_matrix(&instances, &meshes, None, Mat4::IDENTITY);
    super::select::test_hooks::reset_spatial_tests();

    let mut camera = Selection::default();
    camera.rebuild(&instances, &meshes, matrix, [0; 3]);
    assert_eq!(super::select::test_hooks::spatial_tests(), [1, 0]);

    super::select::test_hooks::reset_spatial_tests();
    let mut cascade = Selection {
        casters_only: true,
        gpu_cull_candidates: true,
        ..Selection::default()
    };
    cascade.rebuild(&instances, &meshes, matrix, [0; 3]);
    assert_eq!(super::select::test_hooks::spatial_tests(), [0, 0]);
    assert_eq!(cascade.stats.drawn_per_lod.iter().sum::<usize>(), 1);
}

use super::*;
use worldrunner_render_plan::{MaterialHandle, MeshHandle, SceneObject};

#[test]
fn non_caster_does_not_extend_fit_but_remains_in_camera_selection() {
    let source = scene();
    let mut instances = Instances::new(&source);
    let meshes = [MeshSelection::new(&mesh())];
    let object = SceneObject::new(
        transform([0, 0, -3_000]),
        MeshHandle::from_raw(0),
        MaterialHandle::from_raw(0),
    );
    assert!(object.casts_shadow());
    let handle = instances
        .add(object.with_casts_shadow(false), true)
        .unwrap();
    assert_eq!(
        caster_matrix(&instances, &meshes, None, Mat4::IDENTITY),
        Mat4::IDENTITY
    );
    instances.set_object(handle, object).unwrap();
    let extended = caster_matrix(&instances, &meshes, None, Mat4::IDENTITY);
    assert_ne!(extended, Mat4::IDENTITY);
    instances
        .set_object(handle, object.with_casts_shadow(false))
        .unwrap();
    let mut camera = Selection::default();
    camera.rebuild(&instances, &meshes, extended, [0; 3]);
    let mut casters = Selection {
        casters_only: true,
        ..Selection::default()
    };
    casters.rebuild(&instances, &meshes, extended, [0; 3]);
    assert_eq!(camera.stats.drawn_per_lod.iter().sum::<usize>(), 1);
    assert_eq!(casters.stats.drawn_per_lod.iter().sum::<usize>(), 0);
}

#[test]
fn shadow_only_placement_casts_and_extends_fit_but_leaves_camera_selection() {
    let source = scene();
    let mut instances = Instances::new(&source);
    let meshes = [MeshSelection::new(&mesh())];
    let object = SceneObject::new(
        transform([0, 0, -3_000]),
        MeshHandle::from_raw(0),
        MaterialHandle::from_raw(0),
    );
    assert!(!object.shadow_only());
    let handle = instances.add(object.with_shadow_only(true), true).unwrap();
    let extended = caster_matrix(&instances, &meshes, None, Mat4::IDENTITY);
    assert_ne!(extended, Mat4::IDENTITY);
    let counts = |instances: &Instances| {
        let mut camera = Selection::default();
        camera.rebuild(instances, &meshes, extended, [0; 3]);
        let mut casters = Selection {
            casters_only: true,
            ..Selection::default()
        };
        casters.rebuild(instances, &meshes, extended, [0; 3]);
        [camera, casters].map(|selection| selection.stats.drawn_per_lod.iter().sum::<usize>())
    };
    assert_eq!(counts(&instances), [0, 1]);
    // Shadow-only adds nothing when the placement does not cast.
    instances
        .set_object(
            handle,
            object.with_shadow_only(true).with_casts_shadow(false),
        )
        .unwrap();
    assert_eq!(counts(&instances), [0, 0]);
    instances.set_object(handle, object).unwrap();
    assert_eq!(counts(&instances), [1, 1]);
    // A hidden placement stays out of the casters too.
    instances.set_visible(handle, false).unwrap();
    instances
        .set_object(handle, object.with_shadow_only(true))
        .unwrap();
    assert_eq!(counts(&instances), [0, 0]);
}

#[test]
fn batch_view_flags_refresh_after_object_changes_and_removal() {
    let source = scene();
    let mut instances = Instances::new(&source);
    let meshes = [MeshSelection::new(&mesh())];
    let object = SceneObject::new(
        transform([0, 0, -3_000]),
        MeshHandle::from_raw(0),
        MaterialHandle::from_raw(0),
    )
    .with_shadow_only(true);
    let handle = instances.add(object, true).unwrap();
    let view = caster_matrix(&instances, &meshes, None, Mat4::IDENTITY);
    let mut camera = Selection::default();
    let mut casters = Selection {
        casters_only: true,
        ..Selection::default()
    };
    let select = |instances: &Instances, camera: &mut Selection, casters: &mut Selection| {
        let mut views = [(view, camera), (view, casters)];
        with_placements(
            instances,
            &meshes,
            [0; 3],
            Vec3::ZERO,
            &parking_lot::RwLock::default(),
            |placements| placements.select_each(&mut views, super::test_hooks::tasks(), 1),
        );
    };

    select(&instances, &mut camera, &mut casters);

    assert!(camera.ranges.is_empty());
    assert_eq!(casters.stats.drawn_per_lod.iter().sum::<usize>(), 1);

    instances
        .set_object(handle, object.with_shadow_only(false))
        .unwrap();
    select(&instances, &mut camera, &mut casters);
    assert_eq!(camera.stats.drawn_per_lod.iter().sum::<usize>(), 1);

    instances.remove(handle).unwrap();
    select(&instances, &mut camera, &mut casters);
    assert!(camera.ranges.is_empty());
    assert!(casters.ranges.is_empty());
}
