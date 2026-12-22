use super::*;
use worldrunner_render_plan::{
    MaterialHandle, MeshHandle, SceneGeometry, SceneParts, SceneResources,
};

#[test]
fn handle_slot_reuse_increments_generation_and_keeps_scene_identity() {
    let scene = RenderScene::new(SceneParts {
        resources: SceneResources::new(vec![], vec![]).unwrap(),
        geometry: SceneGeometry::new(vec![], vec![]).unwrap(),
        terrain: None,
        effects: None,
    })
    .unwrap();
    let mut instances = Instances::new(&scene);
    instances.mesh_count += 1;
    instances.pipelines.push(0);
    let object = SceneObject::new(
        SceneTransform::IDENTITY,
        MeshHandle::from_raw(0),
        MaterialHandle::from_raw(0),
    );
    let first = instances.add(object, true).unwrap();
    let survivor = instances.add(object, true).unwrap();
    instances.remove(first).unwrap();
    let replacement = instances.add(object, true).unwrap();
    assert_eq!(replacement.slot, first.slot);
    assert_eq!(replacement.scene, first.scene);
    assert_eq!(replacement.generation, first.generation + 1);
    assert_eq!(instances.get(survivor).unwrap(), (object, true));
    assert!(matches!(
        instances.get(first),
        Err(InstanceError::StaleHandle)
    ));
}

#[test]
fn runtime_instance_edits_cannot_silently_ignore_tint() {
    let scene = RenderScene::new(SceneParts {
        resources: SceneResources::new(vec![], vec![]).unwrap(),
        geometry: SceneGeometry::new(vec![], vec![]).unwrap(),
        terrain: None,
        effects: None,
    })
    .unwrap();
    let mut instances = Instances::new(&scene);
    let object = SceneObject::new(
        SceneTransform::IDENTITY,
        MeshHandle::from_raw(0),
        MaterialHandle::from_raw(0),
    )
    .with_tint(worldrunner_render_plan::SceneTint::new([0; 3]).unwrap());
    instances.mesh_count = 1;
    instances.pipelines.push(0);
    let handle = instances.add(object, true).unwrap();
    assert_eq!(instances.get(handle).unwrap().0.tint(), object.tint());
    let mut batch = batch::InstanceBatch::default();
    let slot = batch.add(object, true);
    batch.set_transform(
        slot,
        SceneTransform {
            position_millimeters: [1, 2, 3],
            ..*object.transform()
        },
    );
    assert_eq!(batch.get(slot).0.tint(), object.tint());
    instances.set_visible(handle, false).unwrap();
    let replacement = SceneObject::new(
        *batch.get(slot).0.transform(),
        object.mesh(),
        object.material(),
    )
    .with_tint(worldrunner_render_plan::SceneTint::WHITE);
    instances.set_object(handle, replacement).unwrap();
    assert_eq!(instances.get(handle).unwrap(), (replacement, false));
    assert_rejected_objects_preserve_placement(&mut instances, handle, replacement);
}

fn assert_rejected_objects_preserve_placement(
    instances: &mut Instances,
    handle: InstanceHandle,
    replacement: SceneObject,
) {
    let changed_mesh = SceneObject::new(
        *replacement.transform(),
        MeshHandle::from_raw(1),
        replacement.material(),
    );
    assert!(matches!(
        instances.set_object(handle, changed_mesh),
        Err(InstanceError::ResourcesChanged)
    ));
    let changed_material = SceneObject::new(
        *replacement.transform(),
        replacement.mesh(),
        MaterialHandle::from_raw(1),
    );
    assert!(matches!(
        instances.set_object(handle, changed_material),
        Err(InstanceError::ResourcesChanged)
    ));
    let invalid = SceneObject::new(
        SceneTransform::from_uniform_scale(replacement.transform().position_millimeters, 0),
        replacement.mesh(),
        replacement.material(),
    );
    assert!(matches!(
        instances.set_object(handle, invalid),
        Err(InstanceError::Transform(_))
    ));
    assert_eq!(instances.get(handle).unwrap(), (replacement, false));
}

#[test]
fn a_pose_change_alone_makes_a_skinned_slot_pending_and_a_commit_settles_it() {
    let object = SceneObject::new(
        SceneTransform::IDENTITY,
        MeshHandle::from_raw(0),
        MaterialHandle::from_raw(0),
    );
    let mut batch = batch::InstanceBatch::skinned();
    let slot = batch.add(object, true);
    batch.set_skin(slot, [0, 0, 2, 0]);
    assert_eq!(batch.pending_ranges(), vec![0..1]);
    batch.commit(&batch.pending_ranges());
    assert!(batch.pending_ranges().is_empty());
    // The packed placement is unchanged; only the descriptor names another pose.
    batch.set_skin(slot, [4, 4, 2, 0]);
    assert_eq!(batch.pending_ranges(), vec![0..1]);
    batch.commit(&batch.pending_ranges());
    assert!(batch.pending_ranges().is_empty());
}

fn foliage_object(material: u32) -> SceneObject {
    use worldrunner_render_plan::SceneFoliageWindShape;
    SceneObject::new(
        SceneTransform::IDENTITY,
        MeshHandle::from_raw(0),
        MaterialHandle::from_raw(material),
    )
    .with_foliage_wind_shape(SceneFoliageWindShape::new([1700, 650], 2_500_000).unwrap())
}

fn instance_batches() -> Instances {
    let scene = RenderScene::new(SceneParts {
        resources: SceneResources::new(vec![], vec![]).unwrap(),
        geometry: SceneGeometry::new(vec![], vec![]).unwrap(),
        terrain: None,
        effects: None,
    })
    .unwrap();
    let mut instances = Instances::new(&scene);
    instances.mesh_count = 1;
    instances.pipelines = vec![0, 0];
    instances
}

fn settle_instance_bytes(instances: &mut Instances) {
    for batch in instances.batches.values_mut() {
        let pending = batch.pending_ranges();
        batch.commit(&pending);
    }
}

#[test]
fn installing_an_empty_material_set_preserves_foliage_bytes_and_clean_state() {
    let mut instances = instance_batches();
    let object = foliage_object(0);
    let handle = instances.add(object, true).unwrap();
    settle_instance_bytes(&mut instances);

    instances.set_declared_object_ids(&std::collections::BTreeSet::new());

    let (key, _) = instances.location(handle).unwrap();
    let batch = &instances.batches[&key];
    assert_eq!(batch.bytes, crate::geometry::pack_object(object));
    assert!(batch.pending_ranges().is_empty());
}

#[test]
fn installing_a_material_set_changes_only_placements_of_declared_materials() {
    let mut instances = instance_batches();
    let filler = SceneObject::new(
        SceneTransform::IDENTITY,
        MeshHandle::from_raw(0),
        MaterialHandle::from_raw(1),
    );
    instances.add(filler, true).unwrap();
    let object_a = foliage_object(0);
    let object_b = foliage_object(1);
    let a = instances.add(object_a, true).unwrap();
    let b = instances.add(object_b, true).unwrap();
    settle_instance_bytes(&mut instances);

    instances.set_declared_object_ids(&[0].into_iter().collect());

    let (a_key, a_position) = instances.location(a).unwrap();
    let (b_key, b_position) = instances.location(b).unwrap();
    assert_eq!(
        &instances.batches[&a_key].bytes[a_position * crate::geometry::INSTANCE_BYTES
            + crate::geometry::INSTANCE_OBJECT_ID_OFFSET
            ..a_position * crate::geometry::INSTANCE_BYTES
                + crate::geometry::INSTANCE_OBJECT_ID_OFFSET
                + std::mem::size_of::<u32>()],
        &u32::try_from(a.slot).unwrap().to_le_bytes()
    );
    assert_eq!(
        &instances.batches[&b_key].bytes[b_position * crate::geometry::INSTANCE_BYTES
            ..(b_position + 1) * crate::geometry::INSTANCE_BYTES],
        crate::geometry::pack_object(object_b)
    );
}

#[test]
fn withdrawing_a_declaration_restores_foliage_pack_bytes() {
    let mut instances = instance_batches();
    let object = foliage_object(0);
    let handle = instances.add(object, true).unwrap();
    instances.set_declared_object_ids(&[0].into_iter().collect());

    instances.set_declared_object_ids(&std::collections::BTreeSet::new());

    let (key, position) = instances.location(handle).unwrap();
    assert_eq!(
        &instances.batches[&key].bytes[position * crate::geometry::INSTANCE_BYTES
            ..(position + 1) * crate::geometry::INSTANCE_BYTES],
        crate::geometry::pack_object(object)
    );
}

#[test]
fn installed_declaration_survives_add_edit_and_mirrored_batch_move() {
    let mut instances = instance_batches();
    instances.set_declared_object_ids(&[0].into_iter().collect());
    let object = foliage_object(0);
    let added = instances.add(object, true).unwrap();
    let edited_object = object.with_transform(SceneTransform {
        position_millimeters: [300, 0, 0],
        ..SceneTransform::IDENTITY
    });
    instances.set_object(added, edited_object).unwrap();
    let moved = instances.add(object, true).unwrap();
    let mirrored = object.with_transform(SceneTransform::from_basis(
        [0; 3],
        [[-1_000_000, 0, 0], [0, 1_000_000, 0], [0, 0, 1_000_000]],
    ));
    instances.set_object(moved, mirrored).unwrap();

    for handle in [added, moved] {
        let (key, position) = instances.location(handle).unwrap();
        assert_eq!(
            &instances.batches[&key].bytes[position * crate::geometry::INSTANCE_BYTES
                + crate::geometry::INSTANCE_OBJECT_ID_OFFSET
                ..position * crate::geometry::INSTANCE_BYTES
                    + crate::geometry::INSTANCE_OBJECT_ID_OFFSET
                    + std::mem::size_of::<u32>()],
            &u32::try_from(handle.slot).unwrap().to_le_bytes()
        );
    }
}

fn foliage_object_on_mesh(mesh: u32, material: u32) -> SceneObject {
    use worldrunner_render_plan::SceneFoliageWindShape;
    SceneObject::new(
        SceneTransform::IDENTITY,
        MeshHandle::from_raw(mesh),
        MaterialHandle::from_raw(material),
    )
    .with_foliage_wind_shape(SceneFoliageWindShape::new([1700, 650], 2_500_000).unwrap())
}

#[test]
fn declared_foliage_material_is_found_independently_of_its_mesh_index() {
    let mut instances = instance_batches();
    instances.mesh_count = 2;
    let object = foliage_object_on_mesh(1, 0);
    instances.add(object, true).unwrap();

    assert!(instances.declared_materials_have_foliage(&[0].into_iter().collect()));
}

#[test]
fn foliage_mesh_index_alone_does_not_count_as_a_declared_material() {
    let mut instances = instance_batches();
    instances.mesh_count = 2;
    let object = foliage_object_on_mesh(1, 0);
    instances.add(object, true).unwrap();

    assert!(!instances.declared_materials_have_foliage(&[1].into_iter().collect()));
}
