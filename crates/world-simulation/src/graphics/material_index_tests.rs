use super::*;
use crate::graphics::MaterialEdit;
use crate::{
    ComponentDesc, ObjectDesc, PresentationChanges, PresentationCursor, PresentationKinds,
    WorldSettings, ui::CanvasRenderer,
};

fn world() -> World {
    World::new(WorldSettings::default()).unwrap()
}

fn shader(world: &mut World, name: &str) -> ShaderId {
    world
        .create_shader(crate::graphics::WorldShader {
            name: name.to_owned(),
            source: None,
        })
        .unwrap()
}

#[test]
fn material_index_tracks_renderer_owner_writes_only() {
    let mut world = world();
    let shader = shader(&mut world, "indexed");
    let material = world.create_material(shader).unwrap();
    let mut owners = Vec::new();
    for index in 0..24 {
        let owner = world.create_object(ObjectDesc::default()).unwrap();
        if index % 6 == 0 {
            let renderer = CanvasRenderer {
                material_count: 1,
                ..CanvasRenderer::default()
            }
            .with_material(false, 0, 1, Some(material))
            .unwrap();
            world
                .add_component(owner, ComponentDesc::CanvasRenderer(renderer))
                .unwrap();
            owners.push(owner);
        }
    }
    assert_eq!(world.material_renderer_owners(material), owners);
}

#[test]
fn material_index_finds_pop_slot_zero_and_deduplicates_both_slots() {
    let mut world = world();
    let shader = shader(&mut world, "pop-index");
    let material = world.create_material(shader).unwrap();
    let pop_owner = world.create_object(ObjectDesc::default()).unwrap();
    let pop_renderer = CanvasRenderer {
        pop_material_count: 1,
        pop_world_material: Some(material),
        ..CanvasRenderer::default()
    };
    world
        .add_component(pop_owner, ComponentDesc::CanvasRenderer(pop_renderer))
        .unwrap();
    assert_eq!(world.material_renderer_owners(material), [pop_owner]);

    let both_owner = world.create_object(ObjectDesc::default()).unwrap();
    let both = CanvasRenderer {
        material_count: 1,
        pop_material_count: 1,
        pop_world_material: Some(material),
        ..CanvasRenderer::default()
    }
    .with_material(false, 0, 1, Some(material))
    .unwrap();
    world
        .add_component(both_owner, ComponentDesc::CanvasRenderer(both))
        .unwrap();
    assert_eq!(
        world.material_renderer_owners(material),
        [pop_owner, both_owner]
    );
}

#[test]
fn replacing_one_slot_of_a_shared_material_keeps_the_renderer_indexed() {
    let mut world = world();
    let shader = shader(&mut world, "shared-slot");
    let material = world.create_material(shader).unwrap();
    let owner = world.create_object(ObjectDesc::default()).unwrap();
    let handle = world
        .add_component(
            owner,
            ComponentDesc::CanvasRenderer(CanvasRenderer {
                material_count: 1,
                pop_material_count: 1,
                world_material: Some(material),
                pop_world_material: Some(material),
                ..CanvasRenderer::default()
            }),
        )
        .unwrap();
    assert_eq!(world.material_renderer_owners(material), [owner]);
    world
        .set_component(
            handle,
            ComponentDesc::CanvasRenderer(CanvasRenderer {
                material_count: 1,
                pop_material_count: 1,
                world_material: Some(material),
                pop_world_material: None,
                ..CanvasRenderer::default()
            }),
        )
        .unwrap();
    assert_eq!(
        world.material_renderer_owners(material),
        [owner],
        "clearing only the pop slot keeps the main slot indexed"
    );
    world
        .set_component(
            handle,
            ComponentDesc::CanvasRenderer(CanvasRenderer {
                material_count: 1,
                pop_material_count: 1,
                world_material: None,
                pop_world_material: Some(material),
                ..CanvasRenderer::default()
            }),
        )
        .unwrap();
    assert_eq!(
        world.material_renderer_owners(material),
        [owner],
        "clearing only the main slot keeps the pop slot indexed"
    );
    world
        .set_component(
            handle,
            ComponentDesc::CanvasRenderer(CanvasRenderer {
                material_count: 1,
                pop_material_count: 1,
                ..CanvasRenderer::default()
            }),
        )
        .unwrap();
    assert!(
        world.material_renderer_owners(material).is_empty(),
        "clearing both slots removes the renderer from the material index"
    );
}

#[test]
fn moving_from_both_slots_to_the_pop_slot_keeps_the_renderer_indexed() {
    let mut world = world();
    let shader = shader(&mut world, "both-to-pop");
    let material = world.create_material(shader).unwrap();
    let owner = world.create_object(ObjectDesc::default()).unwrap();
    let held = |main| {
        ComponentDesc::CanvasRenderer(CanvasRenderer {
            material_count: 1,
            pop_material_count: 1,
            world_material: main,
            pop_world_material: Some(material),
            ..CanvasRenderer::default()
        })
    };
    let handle = world.add_component(owner, held(Some(material))).unwrap();
    world.set_component(handle, held(None)).unwrap();
    assert_eq!(
        world.material_renderer_owners(material),
        [owner],
        "the pop slot still holds the material"
    );
}

#[test]
fn unchanged_material_write_does_not_publish_an_invalidation() {
    let mut world = world();
    let shader = shader(&mut world, "unchanged");
    let material = world.create_material(shader).unwrap();
    let owner = world.create_object(ObjectDesc::default()).unwrap();
    let renderer = CanvasRenderer {
        material_count: 1,
        ..CanvasRenderer::default()
    }
    .with_material(false, 0, 1, Some(material))
    .unwrap();
    world
        .add_component(owner, ComponentDesc::CanvasRenderer(renderer))
        .unwrap();
    world
        .edit_material(material, MaterialEdit::RenderQueue(7))
        .unwrap();
    let PresentationChanges::Changes { cursor, .. } =
        world.changes_since(PresentationCursor::default(), PresentationKinds::ALL)
    else {
        panic!("new world returned a full resync");
    };
    world
        .edit_material(material, MaterialEdit::RenderQueue(7))
        .unwrap();
    assert_eq!(
        world.changes_since(cursor, PresentationKinds::ALL),
        PresentationChanges::Changes {
            cursor,
            changes: Vec::new(),
        }
    );
}

#[test]
fn shader_index_tracks_only_materials_of_that_shader() {
    let mut world = world();
    let selected = shader(&mut world, "selected");
    let other = shader(&mut world, "other");
    let selected_materials = (0..3)
        .map(|_| world.create_material(selected).unwrap())
        .collect::<Vec<_>>();
    world.create_material(other).unwrap();
    assert_eq!(world.shader_material_ids(selected), selected_materials);
}

fn renderer(material: MaterialId) -> ComponentDesc {
    ComponentDesc::CanvasRenderer(CanvasRenderer {
        material_count: 1,
        world_material: Some(material),
        ..CanvasRenderer::default()
    })
}

fn add_renderer(
    world: &mut World,
    material: MaterialId,
) -> (crate::ObjectHandle, crate::ComponentHandle) {
    let owner = world.create_object(ObjectDesc::default()).unwrap();
    let component = world.add_component(owner, renderer(material)).unwrap();
    (owner, component)
}

// The old invalidation scanned all stored components, including pending retirements and
// unpublished constructions, and emitted one event per matching component in slot order.
fn scan_material(world: &World, material: MaterialId) -> Vec<crate::ObjectHandle> {
    world
        .component_store()
        .iter(world.identity)
        .filter_map(|(_, component)| {
            matches!(&component.desc, ComponentDesc::CanvasRenderer(renderer)
            if renderer.world_material == Some(material))
            .then_some(component.object)
        })
        .collect()
}

fn scan_shader(world: &World, shader: ShaderId) -> Vec<crate::ObjectHandle> {
    world
        .materials()
        .filter(|(_, material)| material.shader == shader)
        .flat_map(|(id, _)| scan_material(world, id))
        .collect()
}

fn assert_events(world: &World, cursor: PresentationCursor, owners: Vec<crate::ObjectHandle>) {
    use crate::presentation_revisions::{PresentationChange, PresentationKind};
    let count = u64::try_from(owners.len()).unwrap();
    let changes = owners
        .into_iter()
        .zip(cursor.0 + 1..)
        .map(|(object, revision)| PresentationChange {
            revision,
            object,
            kind: PresentationKind::Render,
            deleted: false,
        })
        .collect();
    assert_eq!(
        world.changes_since(cursor, PresentationKinds::ALL),
        PresentationChanges::Changes {
            cursor: PresentationCursor(cursor.0 + count),
            changes,
        }
    );
}

fn assert_material_write(world: &mut World, material: MaterialId) {
    let expected = scan_material(world, material);
    let cursor = PresentationCursor(world.next_presentation_change);
    let queue = world.material(material).unwrap().render_queue + 1;
    world
        .edit_material(material, MaterialEdit::RenderQueue(queue))
        .unwrap();
    assert_events(world, cursor, expected);
}

fn assert_shader_write(world: &mut World, shader: ShaderId) {
    let expected = scan_shader(world, shader);
    let cursor = PresentationCursor(world.next_presentation_change);
    let mut updated = world.shader(shader).unwrap().clone();
    updated.name.push('!');
    world.update_shader(shader, updated).unwrap();
    assert_events(world, cursor, expected);
}

#[test]
fn renderer_lifecycle_invalidations_match_scan_order() {
    let mut world = world();
    let shader = shader(&mut world, "lifecycle");
    let material = world.create_material(shader).unwrap();
    let other = world.create_material(shader).unwrap();
    let (first, old) = add_renderer(&mut world, material);
    let (second, second_renderer) = add_renderer(&mut world, material);
    assert_material_write(&mut world, material);
    world
        .set_component(second_renderer, renderer(other))
        .unwrap();
    assert_material_write(&mut world, material);
    assert_material_write(&mut world, other);

    world.destroy_component(old).unwrap();
    let replacement = world.add_component(first, renderer(material)).unwrap();
    assert_material_write(&mut world, material);
    let blank = world.create_object(ObjectDesc::default()).unwrap();
    world.retire_component(old);
    assert_material_write(&mut world, material);
    let reused = world.add_component(blank, renderer(material)).unwrap();
    assert_eq!(old.identity_parts().1, reused.identity_parts().1);
    assert_ne!(old, reused);
    world.retire_component(old);
    assert_material_write(&mut world, material);
    world.remove_component(replacement).unwrap();
    world.destroy_object(second).unwrap();
    assert_material_write(&mut world, material);
    assert_material_write(&mut world, other);
}

#[test]
fn construction_and_clone_invalidations_match_scan_order() {
    let mut world = world();
    let shader = shader(&mut world, "construction");
    let material = world.create_material(shader).unwrap();
    let batch = world.begin_construction().unwrap();
    let template = world
        .create_object_in(batch, ObjectDesc::default())
        .unwrap();
    world.add_component(template, renderer(material)).unwrap();
    assert_material_write(&mut world, material);
    world.publish_construction(batch).unwrap();
    let clone = world.instantiate(template, Some(template)).unwrap();
    let aborted = world.instantiate_unpublished(template, None).unwrap();
    assert_material_write(&mut world, material);
    world.discard_instantiation(&aborted).unwrap();
    assert_material_write(&mut world, material);
    assert!(world.object(clone.root).is_ok());
    world.destroy_object(template).unwrap();
    assert_material_write(&mut world, material);
}

#[test]
fn material_and_shader_lifecycle_invalidations_match_scan_order() {
    let mut world = world();
    let selected = shader(&mut world, "selected");
    let other = shader(&mut world, "other");
    let first = world.create_material(selected).unwrap();
    let second = world.create_material(selected).unwrap();
    let (_, second_renderer) = add_renderer(&mut world, second);
    let (_, first_renderer) = add_renderer(&mut world, first);
    assert_shader_write(&mut world, selected);

    let expected = scan_material(&world, first);
    let cursor = PresentationCursor(world.next_presentation_change);
    world.destroy_material(first).unwrap();
    assert_events(&world, cursor, expected);
    assert!(world.material_renderer_owners(first).is_empty());
    assert_shader_write(&mut world, selected);

    // A raw renderer binding can name a material before its slot is populated.
    let next = MaterialId(first.to_bits() + (1 << u32::BITS));
    world.set_component(first_renderer, renderer(next)).unwrap();
    let expected = scan_material(&world, next);
    let cursor = PresentationCursor(world.next_presentation_change);
    assert_eq!(world.create_material(selected).unwrap(), next);
    assert_events(&world, cursor, expected);
    assert_shader_write(&mut world, selected);

    let expected = scan_material(&world, next);
    let cursor = PresentationCursor(world.next_presentation_change);
    world
        .edit_material(next, MaterialEdit::Shader(other))
        .unwrap();
    assert_events(&world, cursor, expected);
    assert_shader_write(&mut world, selected);
    assert_shader_write(&mut world, other);
    world
        .set_component(second_renderer, renderer(next))
        .unwrap();
    let expected = scan_shader(&world, other);
    let cursor = PresentationCursor(world.next_presentation_change);
    world.destroy_shader(other).unwrap();
    assert_events(&world, cursor, expected);
}

#[test]
fn material_write_visits_no_component_slots() {
    let mut world = world();
    let shader = shader(&mut world, "visit budget");
    let bound = world.create_material(shader).unwrap();
    let unbound = world.create_material(shader).unwrap();
    let (owner, _) = add_renderer(&mut world, bound);
    for _ in 0..64 {
        let object = world.create_object(ObjectDesc::default()).unwrap();
        world
            .add_component(
                object,
                ComponentDesc::Script {
                    assembly: "Test".into(),
                    type_name: "Unrelated".into(),
                },
            )
            .unwrap();
    }
    crate::handles::arena_visits();
    assert!(scan_material(&world, unbound).is_empty());
    assert_eq!(crate::handles::arena_visits(), 130);
    for (material, expected) in [(unbound, vec![]), (bound, vec![owner])] {
        let cursor = PresentationCursor(world.next_presentation_change);
        world
            .edit_material(material, MaterialEdit::RenderQueue(2000))
            .unwrap();
        assert_eq!(crate::handles::arena_visits(), 0);
        assert_events(&world, cursor, expected);
    }
}

#[test]
fn only_bit_identical_property_writes_can_skip_invalidation() {
    let mut world = world();
    let shader = shader(&mut world, "signed zero");
    let material = world.create_material(shader).unwrap();
    let (owner, _) = add_renderer(&mut world, material);
    for (value, expected) in [(0.0, vec![owner]), (-0.0, vec![owner]), (-0.0, vec![])] {
        let cursor = PresentationCursor(world.next_presentation_change);
        let generation = world.material(material).unwrap().generation;
        world
            .edit_material(
                material,
                MaterialEdit::Property(PropertyValue::Float("input".into(), value)),
            )
            .unwrap();
        assert_events(&world, cursor, expected);
        let updated = world.material(material).unwrap();
        assert_eq!(updated.generation, generation + 1);
        assert_eq!(
            updated.properties.float("input").unwrap().to_bits(),
            value.to_bits()
        );
    }
}
