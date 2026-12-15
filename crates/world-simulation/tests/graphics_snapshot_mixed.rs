//! Mixed typed graphics snapshots and renderer views.

use std::collections::BTreeMap;

use glam::{Quat, Vec3};
use worldrunner_world_simulation::graphics::{
    ComputeKernel, ComputeShaderId, GraphicsSnapshot, MaterialEdit, MaterialId, OffscreenWork,
    PropertyValue, RenderTextureId, RendererMesh, ShaderSource, TargetRef, TextureRef, TextureSlot,
    WorldComputeShader,
};
use worldrunner_world_simulation::presentation::{Camera, CameraClear, Projection};
use worldrunner_world_simulation::{MeshRenderer, RendererKind, SkinRoot, World};

mod graphics_world;
use graphics_world::{
    camera, material, render_texture, renderer, renderer_with, shader, snapshot, world,
};

fn snapshot_with_renderer_mask(mask: u32) -> GraphicsSnapshot {
    let mut world = world();
    let camera = camera(&mut world, Camera::default(), Vec3::ZERO, Quat::IDENTITY);
    let renderer = MeshRenderer {
        rendering_layer_mask: mask,
        ..MeshRenderer::default()
    };
    renderer_with(&mut world, (0, true), (1 << 41) + 1, renderer);
    renderer_with(
        &mut world,
        (4, true),
        (1 << 41) + 2,
        MeshRenderer::default(),
    );
    let target = render_texture(&mut world, [8, 8]);
    world
        .record_offscreen(OffscreenWork::CameraRender { camera, target })
        .unwrap();
    snapshot(&mut world)
}

fn renderer_masks(snapshot: &GraphicsSnapshot) -> BTreeMap<u64, (u32, u32)> {
    snapshot
        .renderers
        .iter()
        .map(|renderer| {
            let RendererMesh::Asset(mesh) = renderer.mesh else {
                panic!("expected an asset")
            };
            (mesh, (renderer.layer, renderer.rendering_layer_mask))
        })
        .collect()
}

fn slot(texture: TextureRef) -> TextureSlot {
    TextureSlot {
        texture,
        scale: [2.0, 0.5],
        offset: [-1.25, 3.5e-9],
    }
}

/// Every scalar property kind used by the frame.
fn every_property(texture: TextureRef) -> [PropertyValue; 5] {
    let matrix = std::array::from_fn(|index| 0.1 * f32::from(u8::try_from(index).unwrap()) - 0.3);
    [
        PropertyValue::Float("_Float".into(), f32::MIN_POSITIVE),
        PropertyValue::Int("_Int".into(), -7),
        PropertyValue::Vector("_Vector".into(), [1.0 / 3.0, -0.0, 1.0e-30, 3.0e30]),
        PropertyValue::Matrix("_Matrix".into(), matrix),
        PropertyValue::Texture("_Texture".into(), slot(texture)),
    ]
}

fn edit_all(world: &mut World, id: MaterialId, values: [PropertyValue; 5]) {
    for value in values {
        world
            .edit_material(id, MaterialEdit::Property(value))
            .unwrap();
    }
}

/// A world whose frame holds a camera render, a blit with pass -1, a copy and a dispatch, the
/// materials with all five property kinds, a property block, a render texture sampler, global
/// state and renderers, and the snapshot taken from it.
fn full_snapshot() -> GraphicsSnapshot {
    let mut world = world();
    let target = render_texture(&mut world, [16, 8]);
    let other = render_texture(&mut world, [4, 4]);
    let settings = Camera {
        projection: Projection::Perspective,
        clear: CameraClear::DepthOnly,
        background: [0.1, 0.2, 0.3, 0.4],
        depth: -3,
        culling_mask: 0b1_0001,
        viewport: [0.25, 0.0, 0.5, 1.0],
        target_texture: Some(target),
        projection_matrix: Some([0.5; 16]),
        world_to_camera: Some([0.25; 16]),
        ..Camera::default()
    };
    let rotation = Quat::from_rotation_y(0.7);
    let camera = camera(&mut world, settings, Vec3::new(1.0, 2.0, 3.0), rotation);
    let blit_shader = shader(&mut world, "Blit");
    let blit = material(&mut world, blit_shader);
    edit_blit_material(&mut world, blit, other);
    for value in every_property(TextureRef::Asset((1 << 40) + 5)) {
        world.set_global_property(value).unwrap();
    }
    world.set_global_keyword("GLOBAL_ON", true).unwrap();
    add_renderers(&mut world, blit);
    record_work(&mut world, camera, target, blit, other);
    snapshot(&mut world)
}

fn edit_blit_material(world: &mut World, blit: MaterialId, other: RenderTextureId) {
    edit_all(world, blit, every_property(TextureRef::Render(other)));
    let edits = [
        MaterialEdit::Keyword {
            name: "FAST".into(),
            enabled: true,
        },
        MaterialEdit::Pass {
            name: "Shadow".into(),
            enabled: false,
        },
        MaterialEdit::RenderQueue(3000),
    ];
    for edit in edits {
        world.edit_material(blit, edit).unwrap();
    }
}

/// A renderer with a property block, a queue and an empty slot, and one on another layer.
fn add_renderers(world: &mut World, blit: MaterialId) {
    let mut properties = worldrunner_world_simulation::graphics::ShaderProperties::default();
    for value in every_property(TextureRef::None) {
        properties.set(value).unwrap();
    }
    let mut slot_block = worldrunner_world_simulation::graphics::ShaderProperties::default();
    slot_block
        .set(PropertyValue::Texture(
            "_MainTex".into(),
            slot(TextureRef::Asset((1 << 40) + 11)),
        ))
        .unwrap();
    slot_block
        .set(PropertyValue::Texture(
            "_Named".into(),
            slot(TextureRef::Unsent),
        ))
        .unwrap();
    let block = MeshRenderer {
        property_block: Some(properties),
        slot_blocks: BTreeMap::from([(1, slot_block)]),
        render_queue: Some(2450),
        material_count: 2,
        slot_materials: vec![Some(blit), None],
        ..MeshRenderer::default()
    };
    renderer_with(world, (0, true), (1 << 41) + 1, block);
    renderer(world, 4, (1 << 41) + 2, vec![Some(blit)]);
    let bone = renderer(world, 4, (1 << 41) + 3, vec![]);
    let mut skinned = MeshRenderer::of_kind(RendererKind::Skinned);
    skinned.skin.drawn_mesh = (1 << 41) + 4;
    skinned.skin.root = Some(SkinRoot {
        bone,
        bind_pose: std::array::from_fn(|i| f32::from(u8::try_from(i).unwrap())),
    });
    renderer_with(world, (0, true), 0, skinned);
    let mut unrooted = MeshRenderer::of_kind(RendererKind::Skinned);
    unrooted.skin.drawn_mesh = (1 << 41) + 5;
    renderer_with(world, (0, true), 0, unrooted);
}

/// A compute shader with a sized and an unsized kernel, a buffer bound to the first and every
/// kind of value set on it.
fn readback_shader(world: &mut World, other: RenderTextureId) -> ComputeShaderId {
    let compute = world
        .create_compute_shader(WorldComputeShader {
            name: "Readback".into(),
            source: ShaderSource {
                file: "resources.assets".into(),
                path_id: -8167,
            },
            kernels: vec![
                ComputeKernel {
                    name: "Sized".into(),
                    thread_group_size: Some([8, 4, 2]),
                },
                ComputeKernel {
                    name: "Unsized".into(),
                    thread_group_size: None,
                },
            ],
            generation: 0,
        })
        .unwrap();
    let buffer = world.create_compute_buffer(2, 8, 5).unwrap();
    world
        .set_compute_buffer_data(buffer, 3, &[0xDE, 0xAD, 0xBE, 0xEF])
        .unwrap();
    world
        .bind_compute_buffer(compute, 0, "_Output".into(), buffer)
        .unwrap();
    for value in every_property(TextureRef::Render(other)) {
        world.set_compute_property(compute, Some(0), value).unwrap();
    }
    compute
}

fn record_work(
    world: &mut World,
    camera: worldrunner_world_simulation::ComponentHandle,
    target: RenderTextureId,
    blit: MaterialId,
    other: RenderTextureId,
) {
    let compute = readback_shader(world, other);
    let records = [
        OffscreenWork::CameraRender { camera, target },
        OffscreenWork::Blit {
            source: TextureRef::Asset((1 << 40) + 9),
            target: TargetRef::Render(target),
            material: Some(blit),
            pass: -1,
        },
        OffscreenWork::Blit {
            source: TextureRef::None,
            target: TargetRef::Render(other),
            material: None,
            pass: 2,
        },
        OffscreenWork::CopyTexture {
            source: TextureRef::Render(other),
            source_element: 0,
            source_mip: 0,
            target: TargetRef::Render(target),
            target_element: 0,
            target_mip: 0,
        },
    ];
    for record in records {
        world.record_offscreen(record).unwrap();
    }
    world.dispatch_compute(compute, 0, [64, 32, 1]).unwrap();
}

#[test]
fn a_typed_snapshot_keeps_mixed_work_and_its_reachable_sections() {
    let snapshot = full_snapshot();
    // Five records, and the direct writes of every property kind and one keyword ordered ahead of them.
    let direct_writes = every_property(TextureRef::None).len() + 1;
    assert_eq!(snapshot.work.len(), 5 + direct_writes);
    assert!(snapshot.global.is_some() && !snapshot.cameras.is_empty());
    assert!(!snapshot.renderers.is_empty() && !snapshot.compute_buffers.is_empty());
    assert!(matches!(
        snapshot.work[direct_writes],
        OffscreenWork::CameraRender { .. }
    ));
    assert!(matches!(
        snapshot.work[direct_writes + 1],
        OffscreenWork::Blit { pass: -1, .. }
    ));
    assert!(matches!(
        snapshot.work[direct_writes + 2],
        OffscreenWork::Blit { pass: 2, .. }
    ));
    assert!(matches!(
        snapshot.work[direct_writes + 3],
        OffscreenWork::CopyTexture { .. }
    ));
    assert!(matches!(
        snapshot.work[direct_writes + 4],
        OffscreenWork::Dispatch {
            groups: [64, 32, 1],
            ..
        }
    ));
}

#[test]
fn a_renderer_view_keeps_the_block_of_each_slot_apart_from_the_all_slot_block() {
    let snapshot = full_snapshot();
    let blocked = &snapshot.renderers[0];
    assert_eq!(blocked.slot_blocks.keys().copied().collect::<Vec<_>>(), [1]);
    let slot_texture = blocked.slot_blocks[&1].texture("_MainTex").unwrap();
    assert_eq!(slot_texture.texture, TextureRef::Asset((1 << 40) + 11));
    let unsent = blocked.slot_blocks[&1].texture("_Named").unwrap();
    assert_eq!(unsent.texture, TextureRef::Unsent);
    assert!(
        blocked
            .property_block
            .as_ref()
            .unwrap()
            .texture("_MainTex")
            .is_none()
    );
    assert!(snapshot.renderers[1].slot_blocks.is_empty());
}

#[test]
fn a_take_counts_unrooted_skinned_renderers_and_lists_rooted_ones() {
    let full = full_snapshot();
    assert_eq!(full.skinned_not_drawn, 1);
    assert_eq!(
        full.renderers.len(),
        4,
        "the rooted skinned renderer is listed"
    );
}

#[test]
fn renderer_mask_changes_the_typed_snapshot_independently_of_fixture_noise() {
    let baseline = snapshot_with_renderer_mask(1);
    let same_input = snapshot_with_renderer_mask(1);
    let changed_mask = snapshot_with_renderer_mask(0x8000_0004);

    let expected = BTreeMap::from([((1 << 41) + 1, (0, 1)), ((1 << 41) + 2, (4, 1))]);
    assert_eq!(
        renderer_masks(&baseline),
        expected,
        "projection keeps authored and default masks"
    );
    assert_eq!(
        renderer_masks(&same_input),
        expected,
        "equal inputs project equally"
    );
    assert_eq!(
        renderer_masks(&changed_mask),
        BTreeMap::from([((1 << 41) + 1, (0, 0x8000_0004)), ((1 << 41) + 2, (4, 1)),]),
        "projection keeps the changed mask and the separate default renderer"
    );
    assert_ne!(baseline.renderers, changed_mask.renderers);
}
