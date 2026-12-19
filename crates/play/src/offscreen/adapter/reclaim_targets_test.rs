use std::collections::BTreeMap;

use glam::{Quat, Vec3};
use worldrunner_world_simulation::graphics::{
    DrawBatch, OffscreenWork, PropertyValue, RenderTextureId, ShaderProperties, TextureRef,
    WorldRenderTexture, WorldSampler,
};
use worldrunner_world_simulation::presentation::Camera;
use worldrunner_world_simulation::{MeshRenderer, World};

use super::reclaim::{texture_references, visit_work};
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
    let references = texture_references(&frame);

    assert_eq!(
        references.temporaries,
        [ids::temporary(-7, 0), ids::temporary(-7, 1)].into()
    );
    assert_eq!(references.draw_meshes, [1 << 61, 1 << 61]);
}

#[test]
fn work_reference_visitor_visits_each_record_once_in_order() {
    let work = [
        OffscreenWork::ReleaseTemporary { name_id: -8 },
        OffscreenWork::ReleaseTemporary { name_id: 4 },
    ];
    let mut names = Vec::new();

    visit_work(&work, |record| {
        if let OffscreenWork::ReleaseTemporary { name_id } = record {
            names.push(*name_id);
        }
    });

    assert_eq!(names, [-8, 4]);
}
