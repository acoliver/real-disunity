//! A renderer reused from the renderer cache keeps its slot list while the materials and the
//! available shaders are those of the update before, and every change maps as an adapt that keeps
//! nothing does. Each frame is checked against such an adapt.

use glam::{Quat, Vec3};
use worldrunner_render_program::unity::offscreen::frame::OffscreenFrame;
use worldrunner_world_simulation::graphics::{
    GraphicsSnapshot, MaterialId, OffscreenWork, PropertyValue, ShaderId,
};
use worldrunner_world_simulation::{MeshRenderer, World, presentation::Camera};

use super::{Adapted, FrameStorage, MaterialCache, Report, Settings, adapt_retained};
use crate::offscreen::tests::support::{
    available, camera, material, render_texture, renderer_with, set, shader, snapshot, world,
};

const LAYER_ZERO: u32 = 0b01;
const QUEUES: [Option<i32>; 4] = [Some(2000), Some(2500), Some(2000), None];

struct Scene {
    world: World,
    camera: worldrunner_world_simulation::ComponentHandle,
    target: worldrunner_world_simulation::graphics::RenderTextureId,
    /// The shader of `detail`, which a test can make unavailable.
    detail_shader: ShaderId,
    shared: MaterialId,
    count: u8,
    storage: FrameStorage,
    materials: MaterialCache,
}

struct Step {
    report: Report,
    frame: OffscreenFrame,
}

impl Scene {
    /// Even renderers draw `shared` and `detail` on layer 0, odd ones draw `other` on layer 1.
    fn new(count: u8) -> Self {
        let mut world = world();
        let plain = shader(&mut world, "Plain");
        let detail_shader = shader(&mut world, "Detail");
        let shared = material(&mut world, plain);
        let detail = material(&mut world, detail_shader);
        let other = material(&mut world, plain);
        let target = render_texture(&mut world, [8, 8]);
        for i in 0..count {
            let slots = if i % 2 == 0 {
                vec![Some(shared), Some(detail)]
            } else {
                vec![Some(other)]
            };
            renderer_with(
                &mut world,
                (i % 2, true),
                7,
                MeshRenderer {
                    material_count: u32::try_from(slots.len()).unwrap(),
                    slot_materials: slots,
                    render_queue: QUEUES[usize::from(i % 4)],
                    ..MeshRenderer::default()
                },
            );
        }
        let camera = camera(&mut world, Camera::default(), Vec3::ZERO, Quat::IDENTITY);
        Self {
            world,
            camera,
            target,
            detail_shader,
            shared,
            count,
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
        snapshot(&mut self.world)
    }

    fn adapt(&mut self, current: &GraphicsSnapshot, without: Option<ShaderId>) -> Adapted {
        let mut ready = available(current, 1, &[]);
        if let Some(gone) = without {
            ready.shaders.remove(&gone);
        }
        adapt_retained(
            current.into(),
            (&ready).into(),
            &Settings::cameras(),
            (false, None),
            &mut self.storage,
            Some(&mut self.materials),
        )
    }

    /// Adapts `current` through the retained storage, checks the frame against an adapt that keeps
    /// nothing, and recycles the frame like the adapter does.
    fn step(&mut self, current: &GraphicsSnapshot, without: Option<ShaderId>) -> Step {
        let mut ready = available(current, 1, &[]);
        if let Some(gone) = without {
            ready.shaders.remove(&gone);
        }
        let fresh = adapt_retained(
            current.into(),
            (&ready).into(),
            &Settings::cameras(),
            (false, None),
            &mut FrameStorage::uncached(),
            None,
        );
        let retained = self.adapt(current, without);
        assert_eq!(retained.frame.materials, fresh.frame.materials);
        assert_eq!(retained.frame.renderers, fresh.frame.renderers);
        assert_eq!(retained.frame, fresh.frame);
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

    /// Steps `current` and checks it kept every slot list without mapping or checking any.
    fn assert_kept(&mut self, current: &GraphicsSnapshot) -> Step {
        let step = self.step(current, None);
        assert_eq!(step.report.renderer_remaps, 0);
        assert_eq!(step.report.renderer_mappings, 0);
        assert_eq!(step.report.slot_checks, 0);
        assert_eq!(step.report.slots_kept, usize::from(self.count));
        step
    }
}

#[test]
fn steady_updates_keep_every_slot_list_and_its_queued_ids() {
    let mut scene = Scene::new(24);
    let first = scene.take();
    let before = scene.step(&first, None);
    assert!(before.report.renderer_mappings > 0);
    assert_eq!(before.report.slots_kept, 0);
    for _ in 0..3 {
        let again = scene.take();
        let after = scene.assert_kept(&again);
        assert_eq!(after.frame.renderers, before.frame.renderers);
        assert_eq!(after.frame.materials, before.frame.materials);
    }
}

#[test]
fn edited_material_checks_every_slot_list_and_the_update_after_keeps_them() {
    let mut scene = Scene::new(24);
    let first = scene.take();
    scene.step(&first, None);
    set(
        &mut scene.world,
        scene.shared,
        PropertyValue::Float("_Amount".into(), 0.25),
    );
    let edited = scene.take();
    let after = scene.step(&edited, None);
    assert_eq!(after.report.slots_kept, 0);
    assert_eq!(after.report.slot_checks, 24);
    let settled = scene.take();
    scene.assert_kept(&settled);
}

#[test]
fn shader_that_becomes_unavailable_and_available_again_maps_slots_as_a_fresh_adapt() {
    let mut scene = Scene::new(24);
    let first = scene.take();
    let before = scene.step(&first, None);
    let gone = scene.take();
    let without = scene.step(&gone, Some(scene.detail_shader));
    assert_eq!(without.report.slots_kept, 0);
    assert_eq!(without.report.slot_checks, 24);
    // Dropping the detail pairs renumbers the queued ids of the renderers after them too.
    assert!(without.report.remap_slots >= 12);
    assert_ne!(without.frame.renderers, before.frame.renderers);
    let back = scene.take();
    let restored = scene.step(&back, None);
    assert_eq!(restored.report.slots_kept, 0);
    assert!(restored.report.remap_slots >= 12);
    assert_eq!(restored.frame.renderers, before.frame.renderers);
    let settled = scene.take();
    scene.assert_kept(&settled);
}

#[test]
fn render_queue_changes_give_the_queued_ids_a_fresh_adapt_gives() {
    let mut scene = Scene::new(24);
    let first = scene.take();
    scene.step(&first, None);
    // A pair that is new in the middle of the encounter order.
    let mut moved = scene.take();
    moved.renderers.make_mut()[3].render_queue = Some(2600);
    moved.renderer_revisions.make_mut()[3] += 1;
    moved.renderer_content_revisions.make_mut()[3] += 1;
    scene.step(&moved, None);
    let next = scene.take();
    scene.step(&next, None);
    // Every pair of queue 2500 goes away, then returns.
    let mut dropped = scene.take();
    for (index, view) in dropped.renderers.make_mut().iter_mut().enumerate() {
        if view.render_queue == Some(2500) {
            view.render_queue = Some(2000);
            dropped.renderer_revisions.make_mut()[index] += 1;
            dropped.renderer_content_revisions.make_mut()[index] += 1;
        }
    }
    scene.step(&dropped, None);
    let again = scene.take();
    scene.step(&again, None);
    let mut returned = scene.take();
    returned.renderers.make_mut()[5].render_queue = Some(2500);
    returned.renderer_revisions.make_mut()[5] += 1;
    returned.renderer_content_revisions.make_mut()[5] += 1;
    scene.step(&returned, None);
    let settled = scene.take();
    scene.step(&settled, None);
    let last = scene.take();
    scene.assert_kept(&last);
}

#[test]
fn material_no_visible_renderer_uses_is_discarded_and_returns_with_its_renderers() {
    let mut scene = Scene::new(24);
    let first = scene.take();
    let before = scene.step(&first, None);
    let mut narrowed = scene.take();
    for camera in narrowed.cameras.make_mut().values_mut() {
        camera.settings.culling_mask = LAYER_ZERO;
    }
    let after = scene.step(&narrowed, None);
    assert_eq!(after.frame.renderers.len(), 12);
    assert!(after.frame.materials.len() < before.frame.materials.len());
    let restored = scene.take();
    let back = scene.step(&restored, None);
    assert_eq!(back.frame.materials, before.frame.materials);
    let settled = scene.take();
    scene.assert_kept(&settled);
}

/// The allocations of the third update of `count` unchanged renderers.
fn steady_allocations(count: u8) -> u64 {
    let mut scene = Scene::new(count);
    let first = scene.take();
    scene.step(&first, None);
    let warm = scene.take();
    scene.step(&warm, None);
    let current = scene.take();
    let mut adapted = None;
    let measured = allocation_counter::measure(|| {
        adapted = Some(scene.adapt(&current, None));
    });
    let adapted = adapted.unwrap();
    assert_eq!(adapted.report.slots_kept, usize::from(count));
    scene.storage.recycle(adapted.frame, adapted.placements);
    measured.count_total
}

#[test]
fn steady_update_allocations_do_not_grow_with_the_renderers() {
    steady_allocations(64);
    let small = steady_allocations(16);
    let large = steady_allocations(64);
    eprintln!("slot reuse allocations: {small} at 16 renderers, {large} at 64");
    assert!(
        large <= small + 8,
        "allocations grew from {small} at 16 renderers to {large} at 64"
    );
}
