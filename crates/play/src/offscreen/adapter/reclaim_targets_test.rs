use std::collections::BTreeMap;

use glam::{Quat, Vec3};
use worldrunner_world_simulation::graphics::{
    OffscreenWork, PropertyValue, RenderTextureId, ShaderProperties, TextureRef,
};
use worldrunner_world_simulation::presentation::Camera;
use worldrunner_world_simulation::{MeshRenderer, World};

use super::reclaim::texture_references;
use crate::offscreen::ids;
use crate::offscreen::tests::support::{
    IDENTITY, camera, material, render_texture, renderer_with, set, set_global_in_earlier_take,
    shader, snapshot, texture_slot, world,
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
    let references = texture_references(&frame);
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
    assert_eq!(stored, [11, 12, 13, 14, collision].into());
}
