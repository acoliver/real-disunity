use std::collections::BTreeMap;
use std::sync::Arc;

use glam::{Quat, Vec3};
use worldrunner_world_simulation::graphics::{
    DrawBatch, GraphicsSnapshot, MaterialId, OffscreenWork, PropertyValue, RenderTextureId,
    ShaderProperties, TargetRef, TextureRef, WorldRenderTexture, WorldSampler,
};
use worldrunner_world_simulation::presentation::Camera;
use worldrunner_world_simulation::{MeshRenderer, ObjectDesc, World};

use super::reclaim::texture_references;
use super::texture_refs::SectionReferences;
use crate::offscreen::ids;
use crate::offscreen::tests::support::{
    IDENTITY, camera, compute_buffer, material, render_texture, renderer_with, set,
    set_global_in_earlier_take, shader, snapshot, texture_slot, world,
};

fn texture(name: &str, texture: TextureRef) -> PropertyValue {
    PropertyValue::Texture(name.into(), texture_slot(texture))
}

fn add_renderer_references(world: &mut World, block: RenderTextureId, slot: RenderTextureId) {
    let mut properties = ShaderProperties::default();
    properties
        .set(texture("_RendererBlock", TextureRef::Render(block)))
        .unwrap();
    properties
        .set(texture("_RendererBlockAsset", TextureRef::Asset(13)))
        .unwrap();
    let mut slot_properties = ShaderProperties::default();
    slot_properties
        .set(texture("_RendererSlot", TextureRef::Render(slot)))
        .unwrap();
    slot_properties
        .set(texture("_RendererSlotAsset", TextureRef::Asset(14)))
        .unwrap();
    renderer_with(
        world,
        (0, true),
        1,
        MeshRenderer {
            property_block: Some(properties),
            slot_blocks: BTreeMap::from([(0, slot_properties)]),
            ..MeshRenderer::default()
        },
    );
    let camera = camera(world, Camera::default(), Vec3::ZERO, Quat::IDENTITY);
    world
        .record_offscreen(OffscreenWork::Cull {
            id: 900,
            camera,
            culling_mask: u32::MAX,
            planes: Vec::new(),
            options: 0,
        })
        .unwrap();
}

fn add_draw_references(
    world: &mut World,
    material_target: RenderTextureId,
    per_draw: RenderTextureId,
) {
    let shader = shader(world, "draw");
    let material = material(world, shader);
    set(
        world,
        material,
        texture("_Material", TextureRef::Render(material_target)),
    );
    set(
        world,
        material,
        texture("_MaterialAsset", TextureRef::Asset(11)),
    );
    let mut block = ShaderProperties::default();
    block
        .set(texture("_PerDraw", TextureRef::Render(per_draw)))
        .unwrap();
    block
        .set(texture("_DrawAsset", TextureRef::Asset(per_draw.to_bits())))
        .unwrap();
    world
        .record_offscreen(OffscreenWork::DrawMesh {
            mesh: 1,
            matrix: IDENTITY,
            material,
            submesh: 0,
            pass: 0,
            block: Some(Box::new(block)),
            instances: 1,
        })
        .unwrap();
}

#[test]
fn named_targets_include_global_material_and_draw_block_references_only() {
    let mut world = world();
    let [
        global,
        material_target,
        per_draw,
        renderer_block,
        renderer_slot,
        unreferenced,
    ] = std::array::from_fn(|_| render_texture(&mut world, [4, 4]));
    let collision = per_draw.to_bits();
    set_global_in_earlier_take(&mut world, texture("_GlobalAsset", TextureRef::Asset(12)));
    set_global_in_earlier_take(
        &mut world,
        texture("_GlobalTarget", TextureRef::Render(global)),
    );
    add_renderer_references(&mut world, renderer_block, renderer_slot);
    add_draw_references(&mut world, material_target, per_draw);
    let snapshot = snapshot(&mut world);
    assert_eq!(
        snapshot.work.len(),
        2,
        "only the cull and draw belong to this take"
    );
    let frame = (&snapshot).into();
    let references = texture_references(&mut SectionReferences::default(), &frame);
    let named = references.targets;
    let stored = references.stored;

    assert_eq!(
        named,
        [
            global,
            material_target,
            per_draw,
            renderer_block,
            renderer_slot
        ]
        .map(ids::render_texture)
        .into()
    );
    assert!(!named.contains(&ids::render_texture(unreferenced)));
    assert_eq!(*stored, [11, 12, 13, 14, collision].into());
}

fn temporary_desc() -> WorldRenderTexture {
    WorldRenderTexture {
        width: 4,
        height: 4,
        format: 8,
        depth_bits: 0,
        depth_stencil_format: 0,
        mip_count: 1,
        auto_generate_mips: false,
        srgb: false,
        dimension: 2,
        volume_depth: 1,
        sampler: WorldSampler::default(),
        generation: 0,
    }
}

#[test]
fn one_work_visit_collects_draw_meshes_and_temporary_allocations() {
    let mut world = world();
    let desc = temporary_desc();
    let first_shader = shader(&mut world, "mesh");
    let second_shader = shader(&mut world, "mesh2");
    let first_material = material(&mut world, first_shader);
    let second_material = material(&mut world, second_shader);
    let batch_buffer = compute_buffer(&mut world, 1);
    for command in [
        OffscreenWork::AllocateTemporary { name_id: -7, desc },
        OffscreenWork::ReleaseTemporary { name_id: -7 },
        OffscreenWork::AllocateTemporary { name_id: -7, desc },
        OffscreenWork::DrawMesh {
            mesh: 1 << 61,
            matrix: IDENTITY,
            material: first_material,
            submesh: 0,
            pass: 0,
            block: None,
            instances: 1,
        },
        OffscreenWork::DrawMeshBatch {
            mesh: 1 << 61,
            material: second_material,
            submesh: 0,
            pass: 0,
            batch: DrawBatch {
                buffer: batch_buffer,
                offset: 0,
                size: 4,
                metadata: Vec::new().into(),
                visible: vec![0],
                pass_tags: Vec::new().into(),
                layer: 0,
                list: 0,
                split_visibility_mask: 0,
                flags: 0,
            },
        },
    ] {
        world.record_offscreen(command).unwrap();
    }
    let snapshot = snapshot(&mut world);
    let frame = (&snapshot).into();
    let references = texture_references(&mut SectionReferences::default(), &frame);

    assert_eq!(
        references.temporaries,
        [ids::temporary(-7, 0), ids::temporary(-7, 1)].into()
    );
    assert_eq!(references.draw_meshes, [1 << 61, 1 << 61]);
}

fn walked(
    sections: &mut SectionReferences,
    snapshot: &GraphicsSnapshot,
) -> super::reclaim::TextureReferences {
    texture_references(sections, &snapshot.into())
}

fn material_with_texture(world: &mut World, name: &str, texture_ref: TextureRef) -> MaterialId {
    let shader = shader(world, "cached");
    let material = material(world, shader);
    set(world, material, texture(name, texture_ref));
    draw_with(world, material);
    material
}

/// A draw with `material`, which is what puts a material in a take.
fn draw_with(world: &mut World, material: MaterialId) {
    world
        .record_offscreen(OffscreenWork::DrawMesh {
            mesh: 1,
            matrix: IDENTITY,
            material,
            submesh: 0,
            pass: 0,
            block: None,
            instances: 1,
        })
        .unwrap();
}

#[test]
fn frames_sharing_their_sections_walk_them_once_and_still_read_their_own_work() {
    let mut world = world();
    let target = render_texture(&mut world, [4, 4]);
    material_with_texture(&mut world, "_Material", TextureRef::Render(target));
    let first = snapshot(&mut world);
    let mut second = first.clone();
    second.work.make_mut().push(OffscreenWork::Blit {
        source: TextureRef::Asset(77),
        target: TargetRef::CameraTarget,
        material: None,
        pass: 0,
    });
    let mut sections = SectionReferences::default();

    let before = walked(&mut sections, &first);
    let after = walked(&mut sections, &second);

    assert_eq!(sections.walks(), 1, "the second frame reused the sections");
    assert_eq!(before.targets, [ids::render_texture(target)].into());
    assert_eq!(after.targets, before.targets);
    assert!(!before.stored.contains(&77));
    assert!(after.stored.contains(&77), "work is read on every frame");
}

/// `frame` with a blit of the stored texture `identity` added to its work.
fn with_blit_of(frame: &GraphicsSnapshot, identity: u64) -> GraphicsSnapshot {
    let mut frame = frame.clone();
    frame.work.make_mut().push(OffscreenWork::Blit {
        source: TextureRef::Asset(identity),
        target: TargetRef::CameraTarget,
        material: None,
        pass: 0,
    });
    frame
}

#[test]
fn frames_that_name_no_other_stored_texture_share_one_set() {
    let mut world = world();
    material_with_texture(&mut world, "_Material", TextureRef::Asset(31));
    let plain = snapshot(&mut world);
    let mut sections = SectionReferences::default();

    let first = walked(&mut sections, &plain);
    let again = walked(&mut sections, &plain);
    let known = walked(&mut sections, &with_blit_of(&plain, 31));

    assert!(Arc::ptr_eq(&first.stored, &again.stored));
    assert!(Arc::ptr_eq(&first.stored, &known.stored));
}

#[test]
fn a_texture_only_one_frame_names_does_not_reach_the_next_frame() {
    let mut world = world();
    material_with_texture(&mut world, "_Material", TextureRef::Asset(31));
    let plain = snapshot(&mut world);
    let mut sections = SectionReferences::default();

    let before = walked(&mut sections, &plain);
    let blit = walked(&mut sections, &with_blit_of(&plain, 7));
    let after = walked(&mut sections, &plain);

    assert_eq!(*blit.stored, [7, 31].into());
    assert_eq!(*after.stored, [31].into());
    assert!(Arc::ptr_eq(&before.stored, &after.stored));
}

#[test]
fn an_edited_material_is_walked_again_and_its_new_texture_is_named() {
    let mut world = world();
    let material = material_with_texture(&mut world, "_Old", TextureRef::Asset(31));
    let first = snapshot(&mut world);
    set(&mut world, material, texture("_New", TextureRef::Asset(32)));
    draw_with(&mut world, material);
    let second = snapshot(&mut world);
    let mut sections = SectionReferences::default();

    let before = walked(&mut sections, &first);
    let after = walked(&mut sections, &second);

    assert_eq!(sections.walks(), 2);
    assert_eq!(*before.stored, [31].into());
    assert_eq!(*after.stored, [31, 32].into());
}

#[test]
fn a_changed_renderer_block_is_walked_again_and_its_new_texture_is_named() {
    let mut world = world();
    let [block, slot] = std::array::from_fn(|_| render_texture(&mut world, [4, 4]));
    add_renderer_references(&mut world, block, slot);
    let first = snapshot(&mut world);
    let mut second = first.clone();
    let mut properties = ShaderProperties::default();
    properties
        .set(texture("_Changed", TextureRef::Asset(91)))
        .unwrap();
    second.renderers.make_mut()[0].property_block = Some(properties);
    second.renderer_revisions.make_mut()[0] += 1;
    second.renderer_content_revisions.make_mut()[0] += 1;
    let mut sections = SectionReferences::default();

    let before = walked(&mut sections, &first);
    let after = walked(&mut sections, &second);

    assert_eq!(sections.walks(), 2);
    assert_eq!(*before.stored, [13, 14].into());
    assert_eq!(*after.stored, [14, 91].into());
    assert_eq!(after.targets, [ids::render_texture(slot)].into());
}

/// A take with a record that names no texture, which gives it the global state.
fn take_with_work(world: &mut World) -> GraphicsSnapshot {
    world
        .record_offscreen(OffscreenWork::ReleaseTemporary { name_id: 1 })
        .unwrap();
    snapshot(world)
}

fn take_with_cull(
    world: &mut World,
    camera: worldrunner_world_simulation::ComponentHandle,
) -> GraphicsSnapshot {
    world
        .record_offscreen(OffscreenWork::Cull {
            id: 901,
            camera,
            culling_mask: u32::MAX,
            planes: Vec::new(),
            options: 0,
        })
        .unwrap();
    take_with_work(world)
}

#[test]
fn a_changed_global_or_environment_is_walked_again() {
    let mut world = world();
    set_global_in_earlier_take(&mut world, texture("_Global", TextureRef::Asset(41)));
    let first = take_with_work(&mut world);
    set_global_in_earlier_take(&mut world, texture("_Global", TextureRef::Asset(42)));
    let second = take_with_work(&mut world);
    let mut third = second.clone();
    third.environment.make_mut().reflection = None;
    let mut sections = SectionReferences::default();

    let named =
        [&first, &second, &second, &third].map(|snapshot| walked(&mut sections, snapshot).stored);

    assert_eq!(sections.walks(), 3, "the repeated second snapshot reused");
    assert_eq!(*named[0], [41].into());
    assert_eq!(*named[1], [42].into());
    assert_eq!(named[2], named[1]);
}

#[test]
fn moving_a_renderer_reuses_texture_names() {
    let mut world = world();
    let target = render_texture(&mut world, [4, 4]);
    let renderer = renderer_with(
        &mut world,
        (0, true),
        1,
        MeshRenderer {
            property_block: Some(properties_with_texture(
                "_Block",
                TextureRef::Render(target),
            )),
            ..MeshRenderer::default()
        },
    );
    let camera = camera(&mut world, Camera::default(), Vec3::ZERO, Quat::IDENTITY);
    let first = take_with_cull(&mut world, camera);
    assert_eq!(first.renderers.len(), 1);
    world
        .set_local_transform(
            renderer,
            worldrunner_world_simulation::LocalTransform {
                translation: Vec3::X,
                ..Default::default()
            },
        )
        .unwrap();
    let second = take_with_cull(&mut world, camera);
    assert_eq!(second.renderers.len(), 1);
    assert_ne!(
        first.renderers[0].local_to_world[12].to_bits(),
        second.renderers[0].local_to_world[12].to_bits()
    );
    let mut sections = SectionReferences::default();
    let before = walked(&mut sections, &first);
    let after = walked(&mut sections, &second);
    assert_eq!(sections.walks(), 1);
    assert_eq!(after.stored, before.stored);
    assert_eq!(after.targets, before.targets);
}

#[test]
fn walking_then_moving_does_not_hold_the_renderer_table() {
    let mut world = world();
    let target = render_texture(&mut world, [4, 4]);
    let renderer = renderer_with(
        &mut world,
        (0, true),
        1,
        MeshRenderer {
            property_block: Some(properties_with_texture(
                "_Block",
                TextureRef::Render(target),
            )),
            ..MeshRenderer::default()
        },
    );
    let camera = camera(&mut world, Camera::default(), Vec3::ZERO, Quat::IDENTITY);
    let first = take_with_cull(&mut world, camera);
    assert_eq!(first.renderers.len(), 1);
    let mut sections = SectionReferences::default();
    walked(&mut sections, &first);
    drop(first);
    let warm = take_with_cull(&mut world, camera);
    assert_eq!(warm.renderers.len(), 1);
    let warmed_table = warm.renderers.as_ptr();
    let warm_transform = warm.renderers[0].local_to_world;
    drop(warm);
    world
        .set_local_transform(
            renderer,
            worldrunner_world_simulation::LocalTransform {
                translation: Vec3::X,
                ..Default::default()
            },
        )
        .unwrap();
    let moved = take_with_cull(&mut world, camera);
    assert_eq!(moved.renderers.len(), 1);
    assert_ne!(
        moved.renderers[0].local_to_world[12].to_bits(),
        warm_transform[12].to_bits()
    );
    assert_eq!(moved.renderers.as_ptr(), warmed_table);
    assert_eq!(sections.walks(), 1);
}

#[test]
fn a_world_property_block_change_is_walked_again() {
    let mut world = world();
    let [old_target, new_target] = std::array::from_fn(|_| render_texture(&mut world, [4, 4]));
    let (_, component) = renderer_with_property_block(&mut world, old_target);
    let camera = camera(&mut world, Camera::default(), Vec3::ZERO, Quat::IDENTITY);
    let first = take_with_cull(&mut world, camera);
    assert_eq!(first.renderers.len(), 1);
    let worldrunner_world_simulation::ComponentDesc::MeshRenderer(mut changed) =
        world.component(component).unwrap().desc.clone()
    else {
        panic!("expected mesh renderer");
    };
    changed.property_block = Some(properties_with_texture(
        "_Changed",
        TextureRef::Render(new_target),
    ));
    world
        .set_component(
            component,
            worldrunner_world_simulation::ComponentDesc::MeshRenderer(changed),
        )
        .unwrap();
    let second = take_with_cull(&mut world, camera);
    assert_eq!(second.renderers.len(), 1);
    let mut sections = SectionReferences::default();
    let before = walked(&mut sections, &first);
    let after = walked(&mut sections, &second);
    assert_eq!(sections.walks(), 2);
    assert!(before.targets.contains(&ids::render_texture(old_target)));
    assert!(!after.targets.contains(&ids::render_texture(old_target)));
    assert!(after.targets.contains(&ids::render_texture(new_target)));
}

#[test]
fn a_world_slot_block_change_is_walked_again() {
    let mut world = world();
    let [block_target, old_target, new_target] =
        std::array::from_fn(|_| render_texture(&mut world, [4, 4]));
    let (_, component) = renderer_with_property_block(&mut world, block_target);
    let camera = camera(&mut world, Camera::default(), Vec3::ZERO, Quat::IDENTITY);
    set_slot_block(&mut world, component, old_target);
    let first = take_with_cull(&mut world, camera);
    assert_eq!(first.renderers.len(), 1);
    set_slot_block(&mut world, component, new_target);
    let second = take_with_cull(&mut world, camera);
    assert_eq!(second.renderers.len(), 1);
    let mut sections = SectionReferences::default();
    let before = walked(&mut sections, &first);
    let after = walked(&mut sections, &second);
    assert_eq!(sections.walks(), 2);
    assert!(before.targets.contains(&ids::render_texture(old_target)));
    assert!(!after.targets.contains(&ids::render_texture(old_target)));
    assert!(after.targets.contains(&ids::render_texture(new_target)));
    assert!(after.targets.contains(&ids::render_texture(block_target)));
}

fn set_slot_block(
    world: &mut World,
    component: worldrunner_world_simulation::ComponentHandle,
    target: RenderTextureId,
) {
    let worldrunner_world_simulation::ComponentDesc::MeshRenderer(mut renderer) =
        world.component(component).unwrap().desc.clone()
    else {
        panic!("expected mesh renderer");
    };
    renderer.slot_blocks = BTreeMap::from([(
        0,
        properties_with_texture("_Slot", TextureRef::Render(target)),
    )]);
    world
        .set_component(
            component,
            worldrunner_world_simulation::ComponentDesc::MeshRenderer(renderer),
        )
        .unwrap();
}

#[test]
fn adding_and_removing_a_renderer_is_walked_again() {
    let mut world = world();
    let [first_target, second_target] = std::array::from_fn(|_| render_texture(&mut world, [4, 4]));
    let (first_renderer, _) = renderer_with_property_block(&mut world, first_target);
    let camera = camera(&mut world, Camera::default(), Vec3::ZERO, Quat::IDENTITY);
    let first = take_with_cull(&mut world, camera);
    assert_eq!(first.renderers.len(), 1);
    renderer_with_property_block(&mut world, second_target);
    let added = take_with_cull(&mut world, camera);
    assert_eq!(added.renderers.len(), 2);
    world.destroy_object(first_renderer).unwrap();
    let removed = take_with_cull(&mut world, camera);
    assert_eq!(removed.renderers.len(), 1);
    let mut sections = SectionReferences::default();
    assert!(
        walked(&mut sections, &first)
            .targets
            .contains(&ids::render_texture(first_target))
    );
    let added_names = walked(&mut sections, &added);
    assert!(
        added_names
            .targets
            .contains(&ids::render_texture(first_target))
    );
    assert!(
        added_names
            .targets
            .contains(&ids::render_texture(second_target))
    );
    let removed_names = walked(&mut sections, &removed);
    assert!(
        !removed_names
            .targets
            .contains(&ids::render_texture(first_target))
    );
    assert!(
        removed_names
            .targets
            .contains(&ids::render_texture(second_target))
    );
    assert_eq!(sections.walks(), 3);
}

fn renderer_with_property_block(
    world: &mut World,
    target: RenderTextureId,
) -> (
    worldrunner_world_simulation::ObjectHandle,
    worldrunner_world_simulation::ComponentHandle,
) {
    let object = world.create_object(ObjectDesc::default()).unwrap();
    world
        .add_component(
            object,
            worldrunner_world_simulation::ComponentDesc::MeshFilter(
                worldrunner_world_simulation::MeshFilter {
                    mesh: 3,
                    drawn_mesh: 1,
                },
            ),
        )
        .unwrap();
    let component = world
        .add_component(
            object,
            worldrunner_world_simulation::ComponentDesc::MeshRenderer(
                worldrunner_world_simulation::MeshRenderer {
                    material_count: 1,
                    property_block: Some(properties_with_texture(
                        "_Block",
                        TextureRef::Render(target),
                    )),
                    ..Default::default()
                },
            ),
        )
        .unwrap();
    (object, component)
}

fn properties_with_texture(name: &str, texture_ref: TextureRef) -> ShaderProperties {
    let mut properties = ShaderProperties::default();
    properties.set(texture(name, texture_ref)).unwrap();
    properties
}
