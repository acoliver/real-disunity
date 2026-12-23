//! A refresh with nothing left to compute is recognised from the batch's materials and mesh
//! alone, and every change to what a slot stores is still seen: the placements' edits, the
//! relief scale and fade reference of any material the batch draws with, and the mesh's levels.

use super::*;

fn slotted() -> SceneMesh {
    let slots = |materials: &[u32]| {
        (0_u32..)
            .zip(materials)
            .map(|(index, &material)| {
                let range = index * 3..index * 3 + 3;
                SceneLodMaterialSlot::new(MaterialHandle::from_raw(material), range).unwrap()
            })
            .collect::<Vec<_>>()
    };
    let near = level(0);
    let two_triangles =
        SceneMeshLod::new(0, near.vertices().to_vec(), vec![0, 1, 0, 1, 0, 1], None).unwrap();
    SceneMesh::with_distances(
        vec![
            two_triangles.with_material_slots(slots(&[1, 2])).unwrap(),
            level(1).with_material_slots(slots(&[3])).unwrap(),
        ],
        vec![1_000, 2_000],
    )
    .unwrap()
}

/// Materials 1 and 2 share a relief scale; 0 and 3 each have their own.
fn reliefs(scales: [f32; 4]) -> Vec<Material> {
    scales
        .map(|scale| Material {
            impostor: [0.0, scale, 0.0],
            ..Material::default()
        })
        .to_vec()
}

fn warm(selection: &MeshSelection, instances: &mut Instances) {
    instances.add(object(transform([0; 3])), true).unwrap();
    refresh(selection, instances);
}

fn refresh(selection: &MeshSelection, instances: &Instances) {
    let (&key, batch) = instances.batches.iter().next().unwrap();
    placement::refresh(selection, instances, key.2, batch);
}

fn current(selection: &MeshSelection, instances: &Instances) -> bool {
    let (&key, batch) = instances.batches.iter().next().unwrap();
    placement::is_current(selection, instances, key.2, batch)
}

#[test]
fn a_changed_relief_scale_refills_the_boxes_to_match_the_reference() {
    let selection = MeshSelection::new(&slotted());
    let mut instances = instances(&reliefs([0.0, 0.5, 0.5, 1.25]));
    warm(&selection, &mut instances);

    instances.impostor_extents[3][1] = 2.0;
    assert!(!current(&selection, &instances));
    refresh(&selection, &instances);
    assert!(current(&selection, &instances));

    let placed = transform([0; 3]);
    let batch = instances.batches.values().next().unwrap();
    let cached = batch.bounds.read();
    assert_eq!(
        cached.reliefs(),
        [0.0_f32, 0.5, 2.0].map(f32::to_bits).as_slice()
    );
    for stretch in [0.0, 1.37] {
        assert_eq!(
            bits(placement::placement(
                cached.boxes(0),
                cached.reliefs(),
                stretch
            )),
            bits(selection.placement_bounds(&instances, &placed, 0, stretch)),
            "stretch {stretch}"
        );
    }
}
