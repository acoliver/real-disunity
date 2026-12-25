//! A renderer whose revision is unchanged reuses its cached mapping without
//! comparing the whole view.

use glam::{Quat, Vec3};
use worldrunner_world_simulation::graphics::GraphicsSnapshot;
use worldrunner_world_simulation::{ComponentDesc, MeshFilter, MeshRenderer, presentation::Camera};

use super::super::tests::support::{
    available, camera, material, object, render_texture, shader, snapshot, world,
};
use super::{Adapted, FrameStorage, Settings, adapt_retained};

fn adapt(current: &GraphicsSnapshot, storage: &mut FrameStorage) -> Adapted {
    adapt_retained(
        current.into(),
        (&available(current, 1, &[])).into(),
        &Settings::cameras(),
        (false, None),
        storage,
        None,
    )
}

fn scene_with_renderer() -> GraphicsSnapshot {
    let mut world = world();
    let shader = shader(&mut world, "Reuse");
    let mat = material(&mut world, shader);
    let renderer = MeshRenderer {
        material_count: 1,
        slot_materials: vec![Some(mat)],
        ..MeshRenderer::default()
    };
    let object = object(&mut world, 0, Vec3::ZERO, Quat::IDENTITY);
    world
        .add_component(
            object,
            ComponentDesc::MeshFilter(MeshFilter {
                mesh: 3,
                drawn_mesh: 7,
            }),
        )
        .unwrap();
    world
        .add_component(object, ComponentDesc::MeshRenderer(renderer))
        .unwrap();
    let camera = camera(&mut world, Camera::default(), Vec3::ZERO, Quat::IDENTITY);
    let target = render_texture(&mut world, [8, 8]);
    world
        .record_offscreen(
            worldrunner_world_simulation::graphics::OffscreenWork::CameraRender { camera, target },
        )
        .unwrap();
    snapshot(&mut world)
}

#[test]
fn unchanged_revision_reuses_mapping_without_remapping() {
    let current = scene_with_renderer();
    let mut storage = FrameStorage::default();
    let first = adapt(&current, &mut storage);
    assert_eq!(first.report.renderer_remaps, 1);
    storage.recycle(first.frame, first.placements);
    let second = adapt(&current, &mut storage);
    assert_eq!(second.report.renderer_remaps, 0);
    storage.recycle(second.frame, second.placements);
}

#[test]
fn changed_content_revision_remaps_renderer() {
    let mut current = scene_with_renderer();
    let mut storage = FrameStorage::default();
    let first = adapt(&current, &mut storage);
    storage.recycle(first.frame, first.placements);

    current.renderer_revisions.make_mut()[0] += 1;
    current.renderer_content_revisions.make_mut()[0] += 1;
    let edited = adapt(&current, &mut storage);
    assert_eq!(edited.report.remap_view, 1);
    assert_eq!(edited.report.renderer_remaps, 1);
    storage.recycle(edited.frame, edited.placements);
}

#[test]
fn changed_group_sort_key_remaps_renderer() {
    let mut current = scene_with_renderer();
    let mut storage = FrameStorage::default();
    let first = adapt(&current, &mut storage);
    storage.recycle(first.frame, first.placements);

    let view = &mut current.renderers.make_mut()[0];
    view.sort_key = worldrunner_world_simulation::DrawSortKey::ungrouped(0, 1);
    current.renderer_revisions.make_mut()[0] += 1;
    current.renderer_content_revisions.make_mut()[0] += 1;

    let changed = adapt(&current, &mut storage);
    assert_eq!(changed.report.remap_view, 1);
    storage.recycle(changed.frame, changed.placements);
}
