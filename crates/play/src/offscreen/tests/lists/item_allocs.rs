//! The items of script draw lists cost no allocation of their own once the update before has
//! mapped the same scene, and the frame they make is the one an uncached adapt makes.

use glam::{Mat4, Vec3};
use worldrunner_render_program::unity::offscreen::frame::Record;
use worldrunner_world_simulation::graphics::{GraphicsSnapshot, RendererListDesc};

use super::super::super::frame::{Adapted, FrameStorage, Settings, adapt_retained};
use super::{FORWARD, draw, drawing, placed, scene, shaders, snapshot, with_modes, world};

/// Renderers on layers 0 and 1 of a shader that draws forward and casts, under a cull that keeps
/// every layer, with a shadow list and a forward list drawn `copies` times each.
fn scene_of(renderers: u8, copies: usize) -> GraphicsSnapshot {
    let mut world = world();
    let [lit, ..] = shaders(&mut world);
    for number in 0..renderers {
        let at = Vec3::new(f32::from(number), 0.0, 0.0);
        placed(
            &mut world,
            (u64::from(number), number % 2, at),
            &[lit, lit],
            None,
        );
    }
    scene(&mut world, Mat4::IDENTITY, u32::MAX);
    for _ in 0..copies {
        draw(&mut world, drawing(&[FORWARD]));
        draw(
            &mut world,
            RendererListDesc::Shadow {
                cull: 5,
                light_index: 0,
                planes: Vec::new(),
                sphere: [0.0, 0.0, 0.0, 1000.0],
                objects_filter: 0,
                projection: 2,
                use_rendering_layer_mask_test: false,
            },
        );
    }
    snapshot(&mut world)
}

pub(super) fn adapt_with(current: &GraphicsSnapshot, storage: &mut FrameStorage) -> Adapted {
    adapt_retained(
        current.into(),
        (&with_modes(current)).into(),
        &Settings::default(),
        (false, None),
        storage,
        None,
    )
}

fn drawn(adapted: &Adapted) -> usize {
    adapted
        .frame
        .records
        .iter()
        .map(|record| match record {
            Record::Draws(list) => list.draws.len(),
            _ => 0,
        })
        .sum()
}

#[test]
fn lists_adapted_twice_make_the_frame_an_uncached_adapt_makes() {
    let current = scene_of(6, 2);
    let mut storage = FrameStorage::default();
    for update in 0..3 {
        let fresh = adapt_with(&current, &mut FrameStorage::uncached());
        let retained = adapt_with(&current, &mut storage);
        assert_eq!(retained.frame, fresh.frame, "update {update}");
        // 6 renderers of 2 slots, in 2 forward lists and 2 shadow lists.
        assert_eq!(drawn(&retained), 6 * 2 * 4, "update {update}");
        storage.recycle(retained.frame, retained.placements);
    }
}

/// The allocations the third update makes for the items of the lists, with `renderers` renderers:
/// those of a scene that draws each list three times over those of a scene that draws it once.
/// Every copy maps the same renderers, so the difference is the cost of the lists' items alone.
fn item_allocations(renderers: u8) -> u64 {
    let measure = |copies: usize| {
        let current = scene_of(renderers, copies);
        let mut storage = FrameStorage::default();
        for _ in 0..2 {
            let warm = adapt_with(&current, &mut storage);
            storage.recycle(warm.frame, warm.placements);
        }
        let mut adapted = None;
        let measured = allocation_counter::measure(|| {
            adapted = Some(adapt_with(&current, &mut storage));
        });
        let adapted = adapted.unwrap();
        assert_eq!(drawn(&adapted), usize::from(renderers) * 2 * 2 * copies);
        storage.recycle(adapted.frame, adapted.placements);
        measured.count_total
    };
    measure(3).saturating_sub(measure(1))
}

#[test]
fn list_item_allocations_stay_flat_as_the_items_grow() {
    // The lists themselves, their buffers and the report's tag counts may allocate a few times,
    // but not once per item.
    const SLACK: u64 = 24;
    // Process-wide scratch settles on the first large scene.
    item_allocations(64);
    let [small, large] = [4, 64].map(item_allocations);
    assert!(
        large <= small + SLACK,
        "list item allocations grew from {small} at 4 renderers to {large} at 64"
    );
}
