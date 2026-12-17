use std::collections::BTreeMap;

use glam::{Quat, Vec3};
use worldrunner_world_simulation::graphics::{
    GraphicsSnapshot, MaterialEdit, MaterialId, OffscreenWork, PropertyValue, RenderTextureId,
    ShaderProperties, TextureRef,
};
use worldrunner_world_simulation::{ComponentHandle, MeshRenderer, World, presentation::Camera};

use super::{Adapted, FrameStorage, MaterialCache, Settings, adapt_retained};
use crate::offscreen::tests::support::{
    available, camera, material, render_texture, renderer_with, set, set_global_in_earlier_take,
    shader, snapshot, texture_slot, world,
};

struct Scene {
    world: World,
    camera: ComponentHandle,
    sampled: RenderTextureId,
    target: RenderTextureId,
    shared: MaterialId,
    storage: FrameStorage,
    materials: MaterialCache,
}

impl Scene {
    fn new() -> Self {
        let mut world = world();
        let shader = shader(&mut world, "Shared");
        let shared = material(&mut world, shader);
        let detail = material(&mut world, shader);
        world
            .edit_material(
                detail,
                MaterialEdit::Keyword {
                    name: "DETAIL".into(),
                    enabled: true,
                },
            )
            .unwrap();
        let sampled = render_texture(&mut world, [8, 8]);
        let target = render_texture(&mut world, [8, 8]);
        set(
            &mut world,
            shared,
            PropertyValue::Texture("_Map".into(), texture_slot(TextureRef::Render(sampled))),
        );
        set_global_in_earlier_take(
            &mut world,
            PropertyValue::Texture("_Input".into(), texture_slot(TextureRef::Render(sampled))),
        );
        for i in 0..12_u8 {
            let mesh = if i % 3 == 2 { 8 } else { 7 };
            let queue = if i % 3 == 1 { 2500 } else { 2000 };
            let mut slots = vec![Some(shared), Some(detail)];
            if mesh == 8 {
                slots.reverse();
            }
            renderer_with(
                &mut world,
                (i % 2, true),
                mesh,
                MeshRenderer {
                    material_count: 2,
                    slot_materials: slots,
                    render_queue: Some(queue),
                    rendering_layer_mask: 1 << (i % 4),
                    property_block: Some(block(f32::from(i))),
                    slot_blocks: BTreeMap::from([(1, block(-f32::from(i)))]),
                    ..MeshRenderer::default()
                },
            );
        }
        let camera = camera(&mut world, Camera::default(), Vec3::ZERO, Quat::IDENTITY);
        Self {
            world,
            camera,
            sampled,
            target,
            shared,
            storage: FrameStorage::default(),
            materials: MaterialCache::default(),
        }
    }

    fn take(&mut self) -> GraphicsSnapshot {
        self.world
            .record_offscreen(OffscreenWork::CameraRender {
                camera: self.camera,
                target: self.target,
            })
            .unwrap();
        let mut current = snapshot(&mut self.world);
        for (i, view) in (0_u8..).zip(current.renderers.make_mut()) {
            view.local_to_world[12] = f32::from(i);
        }
        current
    }

    fn adapt(&mut self, current: &GraphicsSnapshot) -> Adapted {
        adapt_retained(
            current.into(),
            (&available(current, 1, &[])).into(),
            &Settings::cameras(),
            (false, None),
            &mut self.storage,
            Some(&mut self.materials),
        )
    }

    fn check_frame(&mut self) {
        let current = self.take();
        let mut cold = FrameStorage::uncached();
        let fresh = adapt_retained(
            (&current).into(),
            (&available(&current, 1, &[])).into(),
            &Settings::cameras(),
            (false, None),
            &mut cold,
            None,
        );
        let retained = self.adapt(&current);
        assert_eq!(retained.frame.renderers.len(), 12);
        assert_eq!(retained.frame.materials, fresh.frame.materials);
        assert_eq!(retained.frame, fresh.frame);
        self.storage.recycle(retained.frame, retained.placements);
    }
}

fn block(value: f32) -> ShaderProperties {
    let mut block = ShaderProperties::default();
    block
        .set(PropertyValue::Float("_Override".into(), value))
        .unwrap();
    block
}

#[test]
fn repeated_renderer_keys_map_once_in_a_drain() {
    let mut scene = Scene::new();
    let current = scene.take();
    let mapped = scene.adapt(&current);
    assert_eq!(mapped.frame.renderers.len(), 12);
    assert_eq!(mapped.report.renderer_mappings, 3);
    assert_eq!(mapped.report.mesh_resolutions, 2);
}

#[test]
fn unchanged_globals_do_no_work_and_scripted_writes_copy_once() {
    let mut scene = Scene::new();
    let current = scene.take();
    let _ = scene.adapt(&current);
    let unchanged = scene.take();
    assert_eq!(scene.adapt(&unchanged).report.global_work, [0, 0]);
    set_global_in_earlier_take(&mut scene.world, PropertyValue::Float("_Fog".into(), 0.5));
    scene
        .world
        .set_global_property(PropertyValue::Float("_Fog".into(), 0.75))
        .unwrap();
    let changed = scene.take();
    assert_eq!(scene.adapt(&changed).report.global_work, [1, 1]);
    let settled = scene.take();
    assert_eq!(scene.adapt(&settled).report.global_work, [1, 0]);
    assert_eq!(scene.adapt(&settled).report.global_work, [0, 0]);
}

#[test]
fn recycled_drain_matches_fresh_mapping_after_each_scripted_change() {
    let mut scene = Scene::new();
    scene.check_frame();
    scene.check_frame();
    let mut desc = *scene.world.render_texture(scene.sampled).unwrap();
    desc.width *= 2;
    desc.sampler.filter = 0;
    scene
        .world
        .update_render_texture(scene.sampled, desc)
        .unwrap();
    scene.check_frame();
    set(
        &mut scene.world,
        scene.shared,
        PropertyValue::Float("_Amount".into(), 0.25),
    );
    scene.check_frame();
}
