use std::collections::BTreeMap;

use glam::{Quat, Vec3};
use worldrunner_render_program::ids::RendererId;
use worldrunner_render_program::properties::PropertyValue as RenderValue;
use worldrunner_render_program::unity::offscreen::frame::OffscreenFrame;
use worldrunner_world_simulation::graphics::{
    GraphicsSnapshot, MaterialEdit, MaterialId, OffscreenWork, PropertyValue, RenderTextureId,
    ShaderProperties, TextureRef,
};
use worldrunner_world_simulation::presentation::{Light, LightKind, LightSettings};
use worldrunner_world_simulation::{
    ComponentDesc, ComponentHandle, MeshRenderer, World, presentation::Camera,
};

use super::{Adapted, FrameStorage, MaterialCache, Report, Settings, adapt_retained};
use crate::offscreen::tests::support::{
    available, camera, material, object, render_texture, renderer_with, set,
    set_global_in_earlier_take, shader, snapshot, texture_slot, world,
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
                    property_block: Some(if i == 0 {
                        textured_block(0.0, sampled)
                    } else {
                        block(f32::from(i))
                    }),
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

    /// A scene with two directional lights that affect every rendering layer. The first affects
    /// only layer 2, which no renderer is on, and the second only layer 0, which half of them are
    /// on. A camera that draws layer 2 picks the first, one that does not picks the second.
    fn lit() -> Self {
        let mut scene = Self::new();
        for culling_mask in [LAYER_TWO, LAYER_ZERO] {
            let object = object(&mut scene.world, 0, Vec3::ZERO, Quat::IDENTITY);
            let settings = LightSettings {
                kind: LightKind::Directional,
                culling_mask,
                rendering_layer_mask: u32::MAX,
                ..LightSettings::default()
            };
            let light = Light {
                enabled: true,
                settings,
            };
            scene
                .world
                .add_component(object, ComponentDesc::Light(light))
                .unwrap();
        }
        scene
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
        for revision in current.renderer_revisions.make_mut() {
            *revision = revision.saturating_add(1);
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

    /// Adapts `current` through the retained storage, checks the frame against an uncached adapt
    /// of the same snapshot, and recycles the frame like the adapter does.
    fn step(&mut self, current: &GraphicsSnapshot) -> Step {
        let mut cold = FrameStorage::uncached();
        let fresh = adapt_retained(
            current.into(),
            (&available(current, 1, &[])).into(),
            &Settings::cameras(),
            (false, None),
            &mut cold,
            None,
        );
        let retained = self.adapt(current);
        assert_eq!(retained.frame.materials, fresh.frame.materials);
        assert_eq!(
            super::canonical(&retained.frame),
            super::canonical(&fresh.frame)
        );
        assert_eq!(
            retained.report.unresolved_textures,
            fresh.report.unresolved_textures
        );
        assert_eq!(retained.report.census, fresh.report.census);
        assert_eq!(
            retained.report.renderers_skipped,
            fresh.report.renderers_skipped
        );
        let step = Step {
            report: retained.report,
            frame: retained.frame.clone(),
        };
        self.storage.recycle(retained.frame, retained.placements);
        step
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

const LAYER_ZERO: u32 = 0b01;
const LAYER_ONE: u32 = 0b10;
const LAYER_TWO: u32 = 0b100;

/// The `z` of a renderer's `unity_LightData`, or `None` when it has none.
fn light_z(frame: &OffscreenFrame, id: u64) -> Option<f32> {
    match frame.renderers[&RendererId(id)]
        .per_draw
        .values
        .get("unity_LightData")
    {
        Some(RenderValue::Vector(value)) => Some(value[2]),
        None => None,
        other => panic!("unity_LightData is {other:?}, not a vector"),
    }
}

struct Step {
    report: Report,
    frame: OffscreenFrame,
}

fn reorder_renderers(snapshot: &GraphicsSnapshot, order: &[usize]) -> GraphicsSnapshot {
    let mut reordered = snapshot.clone();
    let renderers = snapshot.renderers.clone();
    *reordered.renderers.make_mut() = order
        .iter()
        .map(|&index| renderers[index].clone())
        .collect();
    let revisions = snapshot.renderer_revisions.clone();
    *reordered.renderer_revisions.make_mut() =
        order.iter().map(|&index| revisions[index]).collect();
    let content_revisions = snapshot.renderer_content_revisions.clone();
    *reordered.renderer_content_revisions.make_mut() = order
        .iter()
        .map(|&index| content_revisions[index])
        .collect();
    for set in reordered.renderer_sets.make_mut() {
        let mut indices: Vec<_> = set
            .iter()
            .filter_map(|&old| {
                let old = usize::try_from(old).ok()?;
                let new = order.iter().position(|&index| index == old)?;
                u32::try_from(new).ok()
            })
            .collect();
        indices.sort_unstable();
        *set = indices;
    }
    reordered
}

fn textured_block(value: f32, texture: RenderTextureId) -> ShaderProperties {
    let mut block = block(value);
    block
        .set(PropertyValue::Texture(
            "_Tex".into(),
            texture_slot(TextureRef::Render(texture)),
        ))
        .unwrap();
    block
}

fn block(value: f32) -> ShaderProperties {
    let mut block = ShaderProperties::default();
    block
        .set(PropertyValue::Float("_Override".into(), value))
        .unwrap();
    block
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

#[test]
fn unchanged_snapshot_maps_no_renderer_again() {
    let mut scene = Scene::new();
    let first = scene.take();
    let before = scene.step(&first);
    assert_eq!(before.report.renderer_remaps, 12);
    let second = scene.take();
    let after = scene.step(&second);
    assert_eq!(after.report.renderer_remaps, 0);
    assert_eq!(after.frame.renderers.len(), 12);
    assert_eq!(after.frame.renderers, before.frame.renderers);
}

#[test]
fn moved_renderer_changes_only_its_draw_values() {
    let mut scene = Scene::new();
    let first = scene.take();
    let before = scene.step(&first);
    let mut moved = scene.take();
    moved.renderers.make_mut()[4].local_to_world[13] = 5.0;
    moved.renderer_revisions.make_mut()[4] += 1;
    let after = scene.step(&moved);
    assert_eq!(after.report.renderer_remaps, 0);
    let changed: Vec<RendererId> = after
        .frame
        .renderers
        .iter()
        .filter(|(id, renderer)| renderer.per_draw != before.frame.renderers[*id].per_draw)
        .map(|(id, _)| *id)
        .collect();
    assert_eq!(changed, [RendererId(4)]);
}

#[test]
fn edited_shared_material_reaches_every_renderer_that_uses_it() {
    let mut scene = Scene::new();
    let first = scene.take();
    let before = scene.step(&first);
    set(
        &mut scene.world,
        scene.shared,
        PropertyValue::Float("_Amount".into(), 0.25),
    );
    let edited = scene.take();
    let after = scene.step(&edited);
    assert_eq!(after.report.renderer_remaps, 0);
    assert_eq!(after.frame.renderers.len(), 12);
    assert_ne!(after.frame.materials, before.frame.materials);
    let amount = |frame: &OffscreenFrame| {
        frame
            .materials
            .values()
            .filter(|material| material.properties.values.get("_Amount").is_some())
            .count()
    };
    assert!(amount(&after.frame) > amount(&before.frame));
}

#[test]
fn edited_property_block_remaps_only_that_renderer() {
    let mut scene = Scene::new();
    let first = scene.take();
    scene.step(&first);
    let mut edited = scene.take();
    edited.renderers.make_mut()[2].property_block = Some(textured_block(2.0, scene.target));
    edited.renderer_revisions.make_mut()[2] += 1;
    edited.renderer_content_revisions.make_mut()[2] += 1;
    let after = scene.step(&edited);
    assert_eq!(after.report.renderer_remaps, 1);
    assert!(
        after.frame.renderers[&RendererId(2)]
            .block
            .textures
            .contains_key("_Tex")
    );
}

#[test]
fn texture_a_block_names_resolving_differently_remaps_that_renderer() {
    let mut scene = Scene::new();
    let first = scene.take();
    let before = scene.step(&first);
    let mut desc = *scene.world.render_texture(scene.sampled).unwrap();
    desc.sampler.filter = 0;
    desc.sampler.aniso_level = 4;
    scene
        .world
        .update_render_texture(scene.sampled, desc)
        .unwrap();
    let changed = scene.take();
    let after = scene.step(&changed);
    assert_eq!(after.report.renderer_remaps, 1);
    assert_ne!(
        after.frame.renderers[&RendererId(0)].block,
        before.frame.renderers[&RendererId(0)].block
    );
}

#[test]
fn removed_renderer_shifts_the_ones_after_it() {
    let mut scene = Scene::new();
    let first = scene.take();
    scene.step(&first);
    let removed = reorder_renderers(&scene.take(), &[0, 1, 2, 4, 5, 6, 7, 8, 9, 10, 11]);
    let after = scene.step(&removed);
    assert_eq!(after.frame.renderers.len(), 11);
    assert_eq!(after.report.renderer_remaps, 0);
    let next = scene.take();
    let _ = scene.step(&next);
}

#[test]
fn renderer_joining_at_front_maps_only_the_new_renderer() {
    let mut scene = Scene::new();
    let first = scene.take();
    scene.step(&first);
    // Renderer 3 has the materials and queue of renderer 0, so the queued material ids stay.
    let without_front = reorder_renderers(&first, &[3, 1, 2, 4, 5, 6, 7, 8, 9, 10, 11]);
    let left = scene.step(&without_front);
    assert_eq!(left.report.renderer_remaps, 0);
    let joined = reorder_renderers(&first, &[0, 3, 1, 2, 4, 5, 6, 7, 8, 9, 10, 11]);
    let after = scene.step(&joined);
    assert_eq!(after.report.renderer_remaps, 1);
    assert_eq!(after.report.remap_new, 1);
}

#[test]
fn same_count_renderer_reorder_keeps_all_mappings() {
    let mut scene = Scene::new();
    let first = scene.take();
    scene.step(&first);
    let reordered = reorder_renderers(&first, &[3, 2, 1, 0, 4, 5, 6, 7, 8, 9, 10, 11]);
    let after = scene.step(&reordered);
    assert_eq!(after.report.renderer_remaps, 0);
}

#[test]
fn renderer_that_left_and_returns_is_mapped_again() {
    let mut scene = Scene::new();
    let first = scene.take();
    scene.step(&first);
    let without = reorder_renderers(&first, &[0, 1, 2, 4, 5, 6, 7, 8, 9, 10, 11]);
    let left = scene.step(&without);
    assert_eq!(left.report.renderer_remaps, 0);
    let returned = scene.step(&first);
    assert_eq!(returned.report.renderer_remaps, 1);
    assert_eq!(returned.report.remap_new, 1);
}

/// Queued material ids follow the order in which the update meets them. Without renderer 0 the
/// first one met has another queue, so every slot list names other ids.
#[test]
fn removal_that_renumbers_queued_materials_remaps_by_slots() {
    let mut scene = Scene::new();
    let first = scene.take();
    scene.step(&first);
    let without_front = reorder_renderers(&first, &[1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11]);
    let after = scene.step(&without_front);
    assert_eq!(after.report.renderer_remaps, 11);
    assert_eq!(after.report.remap_slots, 11);
}

#[test]
fn unchanged_snapshot_builds_no_per_draw_layer_again() {
    // One scene at a time: an array of two would put more than 16 KB on the stack.
    for make in [Scene::new as fn() -> Scene, Scene::lit] {
        let mut scene = make();
        let first = scene.take();
        let before = scene.step(&first);
        assert_eq!(before.report.per_draw_builds, 12);
        let second = scene.take();
        let after = scene.step(&second);
        assert_eq!(after.report.per_draw_builds, 0);
        assert_eq!(after.frame.renderers, before.frame.renderers);
    }
}

#[test]
fn moved_renderer_builds_only_its_own_per_draw_layer() {
    let mut scene = Scene::lit();
    let first = scene.take();
    let before = scene.step(&first);
    let mut moved = scene.take();
    moved.renderers.make_mut()[4].local_to_world[13] = 5.0;
    moved.renderer_revisions.make_mut()[4] += 1;
    let after = scene.step(&moved);
    assert_eq!(after.report.per_draw_builds, 1);
    let changed: Vec<RendererId> = after
        .frame
        .renderers
        .iter()
        .filter(|(id, renderer)| renderer.per_draw != before.frame.renderers[*id].per_draw)
        .map(|(id, _)| *id)
        .collect();
    assert_eq!(changed, [RendererId(4)]);
}

#[test]
fn camera_mask_that_changes_the_light_agreement_rebuilds_the_renderers_it_reaches() {
    let mut scene = Scene::lit();
    let first = scene.take();
    let before = scene.step(&first);
    // The camera draws every layer and picks the light of layer 2, which lights neither.
    assert_eq!(light_z(&before.frame, 0), Some(0.0));
    assert_eq!(light_z(&before.frame, 1), Some(0.0));
    let mut narrowed = scene.take();
    for camera in narrowed.cameras.make_mut().values_mut() {
        camera.settings.culling_mask = LAYER_ZERO | LAYER_ONE;
    }
    // The camera now picks the light of layer 0: its six renderers are lit, layer 1's are not.
    let after = scene.step(&narrowed);
    assert_eq!(after.report.per_draw_builds, 6);
    assert_eq!(light_z(&after.frame, 0), Some(1.0));
    assert_eq!(light_z(&after.frame, 1), Some(0.0));
    let mut restored = scene.take();
    let after = scene.step(&restored);
    assert_eq!(after.report.per_draw_builds, 6);
    assert_eq!(light_z(&after.frame, 0), Some(0.0));
    restored.renderers.make_mut()[1].local_to_world[13] = 2.0;
    restored.renderer_revisions.make_mut()[1] += 1;
    assert_eq!(scene.step(&restored).report.per_draw_builds, 1);
}

#[test]
fn main_light_that_changes_layers_rebuilds_every_renderer_it_changes() {
    let mut scene = Scene::lit();
    let first = scene.take();
    scene.step(&first);
    let mut switched = scene.take();
    switched.lights.make_mut()[0].settings.culling_mask = LAYER_ZERO | LAYER_ONE | LAYER_TWO;
    let after = scene.step(&switched);
    assert_eq!(after.report.per_draw_builds, 12);
    assert_eq!(light_z(&after.frame, 0), Some(1.0));
    assert_eq!(light_z(&after.frame, 1), Some(1.0));
}

#[test]
fn repeated_direct_writes_keep_their_order_without_remapping_the_next_start() {
    let mut scene = Scene::new();
    let fog = PropertyValue::Float("_Fog".into(), 0.5);
    let write = |world: &mut World| {
        world.set_global_property(fog.clone()).unwrap();
        world.set_global_keyword("FOG_ON", true).unwrap();
    };
    write(&mut scene.world);
    snapshot(&mut scene.world);
    let warm = scene.take();
    assert_eq!(scene.adapt(&warm).report.global_work, [1, 0]);
    write(&mut scene.world);
    let repeat = scene.take();
    assert_eq!(repeat.work[0], OffscreenWork::SetGlobal(fog));
    assert_eq!(
        repeat.work[1],
        OffscreenWork::SetGlobalKeyword {
            name: "FOG_ON".into(),
            enabled: true
        }
    );
    assert_eq!(scene.adapt(&repeat).report.global_work, [0, 0]);
    let settled = scene.take();
    assert_eq!(
        settled.global.as_ref().unwrap().generation,
        warm.global.as_ref().unwrap().generation + 2
    );
    assert_eq!(scene.adapt(&settled).report.global_work, [1, 0]);
    scene.world.clear_global_properties();
    let cleared = scene.take();
    assert_ne!(
        cleared.global.as_ref().unwrap().generation,
        settled.global.as_ref().unwrap().generation
    );
    assert_eq!(scene.adapt(&cleared).report.global_work, [1, 0]);
}

#[test]
fn starting_globals_changes_with_new_generations_rebuild_once() {
    let mut scene = Scene::new();
    let mut take = scene.take();
    let _ = scene.adapt(&take);
    for value in [
        PropertyValue::Float("_X".into(), 0.0),
        PropertyValue::Float("_X".into(), -0.0),
        PropertyValue::Int("_X".into(), 1),
        PropertyValue::Vector("_V".into(), [0.0; 4]),
        PropertyValue::Vector("_V".into(), [-0.0; 4]),
        PropertyValue::Matrix("_M".into(), [0.0; 16]),
        PropertyValue::Matrix("_M".into(), [-0.0; 16]),
        PropertyValue::VectorArray("_A".into(), vec![[0.0; 4]]),
        PropertyValue::VectorArray("_A".into(), vec![[0.0; 4], [1.0; 4]]),
        PropertyValue::MatrixArray("_B".into(), vec![[0.0; 16]]),
        PropertyValue::MatrixArray("_B".into(), vec![[-0.0; 16]]),
    ] {
        let global = take.global.make_mut().as_mut().unwrap();
        global.properties.set(value).unwrap();
        global.generation += 1;
        assert_eq!(scene.adapt(&take).report.global_work, [1, 0]);
        assert_eq!(scene.adapt(&take).report.global_work, [0, 0]);
    }
    let global = take.global.make_mut().as_mut().unwrap();
    global.keywords.push("FOG_ON".into());
    global.generation += 1;
    assert_eq!(scene.adapt(&take).report.global_work, [1, 0]);
    let global = take.global.make_mut().as_mut().unwrap();
    global.properties.ints[0].0 = "_Other".into();
    global.generation += 1;
    assert_eq!(scene.adapt(&take).report.global_work, [1, 0]);
    let global = take.global.make_mut().as_mut().unwrap();
    global.properties.textures[0].1.offset[0] = -0.0;
    global.generation += 1;
    assert_eq!(scene.adapt(&take).report.global_work, [1, 0]);
}

#[test]
fn changed_texture_revisions_rebuild_the_starting_globals() {
    let mut scene = Scene::new();
    let warm = scene.take();
    let _ = scene.adapt(&warm);
    let mut desc = *scene.world.render_texture(scene.sampled).unwrap();
    desc.width *= 2;
    scene
        .world
        .update_render_texture(scene.sampled, desc)
        .unwrap();
    let changed = scene.take();
    assert_eq!(
        scene.adapt(&changed).report.global_work,
        [1, 0],
        "the revision the global texture reached changed"
    );
}

#[test]
fn light_only_and_environment_only_changes_rebuild_starting_globals() {
    let mut scene = Scene::lit();
    let warm = scene.take();
    assert_eq!(scene.adapt(&warm).report.global_work, [1, 0]);
    let unchanged = scene.take();
    assert_eq!(scene.adapt(&unchanged).report.global_work, [0, 0]);

    let mut light_changed = scene.take();
    light_changed.lights.make_mut()[0].settings.intensity += 1.0;
    assert_eq!(scene.adapt(&light_changed).report.global_work, [1, 0]);

    let mut environment_changed = scene.take();
    environment_changed.environment.make_mut().ambient = Some(
        worldrunner_world_simulation::graphics::environment::Ambient {
            intensity: 2.0,
            ..Default::default()
        },
    );
    assert_eq!(scene.adapt(&environment_changed).report.global_work, [1, 0]);
}
