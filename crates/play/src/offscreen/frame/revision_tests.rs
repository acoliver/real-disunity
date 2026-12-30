//! Exact revisions: a renderer's `block` layer follows the render textures its blocks
//! name, so a texture regeneration that leaves the view unchanged still gives the
//! renderer a new revision; a material whose texture revision changes gets a new
//! revision; unchanged mappings keep theirs; revisions are unique in a storage.

use glam::{Quat, Vec3};
use worldrunner_render_program::ids::RendererId;
use worldrunner_world_simulation::graphics::{
    GraphicsSnapshot, MaterialId as WorldMaterialId, PropertyValue, RenderTextureId, TextureRef,
};
use worldrunner_world_simulation::{
    ComponentDesc, MeshFilter, MeshRenderer, World, presentation::Camera,
};

use super::super::tests::support::{
    available, camera, material, object, render_texture, renderer_with, shader, snapshot,
    texture_slot, world,
};
use super::{Adapted, FrameStorage, Settings, adapt_retained};

const MESH: u64 = 7;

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

fn adapt_with_materials(
    current: &GraphicsSnapshot,
    storage: &mut FrameStorage,
    cache: &mut super::materials::MaterialCache,
) -> Adapted {
    adapt_retained(
        current.into(),
        (&available(current, 1, &[])).into(),
        &Settings::cameras(),
        (false, None),
        storage,
        Some(cache),
    )
}

fn block_naming(
    texture: RenderTextureId,
) -> worldrunner_world_simulation::graphics::ShaderProperties {
    let mut block = worldrunner_world_simulation::graphics::ShaderProperties::default();
    block
        .set(PropertyValue::Texture(
            "_Map".into(),
            texture_slot(TextureRef::Render(texture)),
        ))
        .unwrap();
    block
}

fn scene_with_textured_block(world: &mut World, mat: WorldMaterialId, sampled: RenderTextureId) {
    // The renderer object needs a layer the camera's default mask sees, and
    // its mesh id must be one `available` offers; `object` puts it on layer 0.

    let renderer = MeshRenderer {
        material_count: 1,
        slot_materials: vec![Some(mat)],
        property_block: Some(block_naming(sampled)),
        ..MeshRenderer::default()
    };
    let object = object(world, 0, Vec3::ZERO, Quat::IDENTITY);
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
    let camera = camera(world, Camera::default(), Vec3::ZERO, Quat::IDENTITY);
    let target = render_texture(world, [8, 8]);
    world
        .record_offscreen(
            worldrunner_world_simulation::graphics::OffscreenWork::CameraRender { camera, target },
        )
        .unwrap();
}

#[test]
fn render_texture_regeneration_under_an_unchanged_view_revises_the_renderer() {
    let mut world = world();
    let shader = shader(&mut world, "Textured");
    let mat = material(&mut world, shader);
    let sampled = render_texture(&mut world, [8, 8]);
    scene_with_textured_block(&mut world, mat, sampled);
    let first_snapshot = snapshot(&mut world);
    let mut storage = FrameStorage::default();
    let first = adapt(&first_snapshot, &mut storage);
    let first_revision = first.frame.renderers[&RendererId(0)].revision;
    assert_ne!(first_revision, 0);
    let first_block = first.frame.renderers[&RendererId(0)].block.clone();
    storage.recycle(first.frame, first.placements);

    let mut description = *world.render_texture(sampled).unwrap();
    description.sampler.filter = 2;
    world.update_render_texture(sampled, description).unwrap();
    // A new take needs the frame's work recorded again.
    world
        .record_offscreen(
            worldrunner_world_simulation::graphics::OffscreenWork::CameraRender {
                camera: first_snapshot.cameras.keys().next().copied().unwrap(),
                target: first_snapshot
                    .work
                    .iter()
                    .find_map(|work| match work {
                        worldrunner_world_simulation::graphics::OffscreenWork::CameraRender {
                            target,
                            ..
                        } => Some(*target),
                        _ => None,
                    })
                    .unwrap(),
            },
        )
        .unwrap();
    let second_snapshot = snapshot(&mut world);
    assert_eq!(
        second_snapshot.renderers.len(),
        1,
        "debug snapshot renderers"
    );
    assert_eq!(
        first_snapshot.renderers[0].local_to_world.map(f32::to_bits),
        second_snapshot.renderers[0]
            .local_to_world
            .map(f32::to_bits),
        "the view itself did not move"
    );
    assert_eq!(
        second_snapshot.renderers[0].property_block, first_snapshot.renderers[0].property_block,
        "the block content did not change"
    );
    assert_eq!(
        second_snapshot.renderers[0].slot_blocks,
        first_snapshot.renderers[0].slot_blocks
    );
    assert_eq!(
        second_snapshot.renderers[0].materials,
        first_snapshot.renderers[0].materials
    );
    assert_eq!(
        second_snapshot.renderers[0].mesh,
        first_snapshot.renderers[0].mesh
    );
    let second = adapt(&second_snapshot, &mut storage);
    let second_revision = second.frame.renderers[&RendererId(0)].revision;
    assert_ne!(second_revision, first_revision);
    assert_ne!(
        second.frame.renderers[&RendererId(0)].block,
        first_block,
        "the sampler of the regenerated texture reaches the block layer"
    );
    let cold = adapt(&second_snapshot, &mut FrameStorage::uncached());
    assert_eq!(
        second.frame.renderers[&RendererId(0)].block,
        cold.frame.renderers[&RendererId(0)].block
    );
}

#[test]
fn unchanged_renderer_and_material_keep_their_revisions_across_adapts() {
    let mut world = world();
    let shader = shader(&mut world, "Steady");
    let mat = material(&mut world, shader);
    let sampled = render_texture(&mut world, [8, 8]);
    scene_with_textured_block(&mut world, mat, sampled);
    let current = snapshot(&mut world);
    let mut storage = FrameStorage::default();
    let mut cache = super::materials::MaterialCache::default();
    let first = adapt_with_materials(&current, &mut storage, &mut cache);
    let first_renderer = first.frame.renderers[&RendererId(0)].revision;
    let first_material = first
        .frame
        .materials
        .values()
        .next()
        .map(|material| material.revision)
        .expect("one material");
    assert_ne!(first_renderer, 0);
    assert_ne!(first_material, 0);
    storage.recycle(first.frame, first.placements);
    let second = adapt_with_materials(&current, &mut storage, &mut cache);
    assert_eq!(second.report.renderer_remaps, 0);
    assert_eq!(second.report.material_rebuilds, 0);
    assert_eq!(
        second.frame.renderers[&RendererId(0)].revision,
        first_renderer
    );
    assert_eq!(
        second.frame.materials.values().next().unwrap().revision,
        first_material
    );
    storage.recycle(second.frame, second.placements);
}

#[test]
fn revisions_are_unique_within_a_storage() {
    let mut world = world();
    let shader = shader(&mut world, "Unique");
    let first_mat = material(&mut world, shader);
    let second_mat = material(&mut world, shader);
    for (x, mat) in [(0.0_f32, first_mat), (1.0, second_mat)] {
        let renderer = MeshRenderer {
            material_count: 1,
            slot_materials: vec![Some(mat)],
            ..MeshRenderer::default()
        };
        let object = object(&mut world, 0, Vec3::new(x, 0.0, 0.0), Quat::IDENTITY);
        world
            .add_component(
                object,
                ComponentDesc::MeshFilter(MeshFilter {
                    mesh: 3,
                    drawn_mesh: MESH,
                }),
            )
            .unwrap();
        world
            .add_component(object, ComponentDesc::MeshRenderer(renderer))
            .unwrap();
    }
    let camera = camera(&mut world, Camera::default(), Vec3::ZERO, Quat::IDENTITY);
    let target = render_texture(&mut world, [8, 8]);
    world
        .record_offscreen(
            worldrunner_world_simulation::graphics::OffscreenWork::CameraRender { camera, target },
        )
        .unwrap();
    let current = snapshot(&mut world);
    let adapted = adapt(&current, &mut FrameStorage::default());
    let renderer_revisions: Vec<u64> = adapted
        .frame
        .renderers
        .values()
        .map(|renderer| renderer.revision)
        .collect();
    assert_eq!(renderer_revisions.len(), 2);
    assert_ne!(renderer_revisions[0], renderer_revisions[1]);
    assert!(renderer_revisions.iter().all(|revision| *revision != 0));
    let material_revisions: Vec<u64> = adapted
        .frame
        .materials
        .values()
        .map(|material| material.revision)
        .collect();
    assert_eq!(material_revisions.len(), 2);
    assert_ne!(material_revisions[0], material_revisions[1]);
    assert!(material_revisions.iter().all(|revision| *revision != 0));
}

#[test]
fn a_material_whose_texture_revision_changes_gets_a_new_revision() {
    use super::super::frame::adaptation::adapt_retained as retained;
    use super::super::frame::materials::MaterialCache;
    use super::super::tests::support::{set, snapshot as take_snapshot, world as new_world};

    let mut world = new_world();
    let shader = shader(&mut world, "Material");
    let mat = material(&mut world, shader);
    let sampled = render_texture(&mut world, [8, 8]);
    let source = render_texture(&mut world, [8, 8]);
    let target = render_texture(&mut world, [8, 8]);
    set(
        &mut world,
        mat,
        PropertyValue::Texture("_Map".into(), texture_slot(TextureRef::Render(sampled))),
    );
    let mut cache = MaterialCache::default();
    let take = |world: &mut World| {
        world
            .record_offscreen(
                worldrunner_world_simulation::graphics::OffscreenWork::Blit {
                    source: TextureRef::Render(source),
                    target: worldrunner_world_simulation::graphics::TargetRef::Render(target),
                    material: Some(mat),
                    pass: 0,
                },
            )
            .unwrap();
        take_snapshot(world)
    };
    let settings = Settings::default();
    let mut storage = FrameStorage::default();
    let first_snapshot = take(&mut world);
    let first = retained(
        (&first_snapshot).into(),
        (&available(&first_snapshot, 1, &[])).into(),
        &settings,
        (false, None),
        &mut storage,
        Some(&mut cache),
    );
    let first_revision = first
        .frame
        .materials
        .values()
        .next()
        .map(|material| material.revision)
        .expect("one material");
    assert_ne!(first_revision, 0);
    let mut description = *world.render_texture(sampled).unwrap();
    description.sampler.filter = 2;
    world.update_render_texture(sampled, description).unwrap();
    let current = take(&mut world);
    let second = retained(
        (&current).into(),
        (&available(&current, 1, &[])).into(),
        &settings,
        (false, None),
        &mut storage,
        Some(&mut cache),
    );
    let second_revision = second
        .frame
        .materials
        .values()
        .next()
        .map(|material| material.revision)
        .expect("one material");
    assert_ne!(second_revision, first_revision);
}

#[test]
fn a_new_storage_starts_revisions_from_one() {
    let mut world = world();
    let shader = shader(&mut world, "Fresh");
    let mat = material(&mut world, shader);
    let sampled = render_texture(&mut world, [8, 8]);
    scene_with_textured_block(&mut world, mat, sampled);
    let current = snapshot(&mut world);
    let adapted = adapt(&current, &mut FrameStorage::default());
    let revisions: Vec<u64> = adapted
        .frame
        .renderers
        .values()
        .map(|renderer| renderer.revision)
        .chain(
            adapted
                .frame
                .materials
                .values()
                .map(|material| material.revision),
        )
        .chain([adapted.frame.globals.revision])
        .collect();
    assert!(
        revisions.contains(&1),
        "a fresh storage hands out revision 1 first: {revisions:?}"
    );
    assert_eq!(
        revisions
            .iter()
            .copied()
            .filter(|revision| *revision == 1)
            .count(),
        1
    );
}

fn strength_block(strength: f32) -> worldrunner_world_simulation::graphics::ShaderProperties {
    let mut block = worldrunner_world_simulation::graphics::ShaderProperties::default();
    block
        .set(PropertyValue::Float("_Strength".into(), strength))
        .unwrap();
    block
}

#[test]
fn an_edited_block_reaches_the_frame_when_a_new_material_rereads_every_renderer() {
    use worldrunner_world_simulation::graphics::OffscreenWork;

    let mut world = world();
    let shader = shader(&mut world, "Edited");
    let mat = material(&mut world, shader);
    let settings = MeshRenderer {
        material_count: 1,
        slot_materials: vec![Some(mat)],
        property_block: Some(strength_block(1.0)),
        ..MeshRenderer::default()
    };
    renderer_with(&mut world, (0, true), MESH, settings.clone());
    let camera = camera(&mut world, Camera::default(), Vec3::ZERO, Quat::IDENTITY);
    let target = render_texture(&mut world, [8, 8]);
    let work = OffscreenWork::CameraRender { camera, target };
    world.record_offscreen(work.clone()).unwrap();
    let first_snapshot = snapshot(&mut world);
    let mut storage = FrameStorage::default();
    let first = adapt(&first_snapshot, &mut storage);
    let first_block = first.frame.renderers[&RendererId(0)].block.clone();
    storage.recycle(first.frame, first.placements);

    let edited = MeshRenderer {
        property_block: Some(strength_block(2.0)),
        ..settings
    };
    world
        .set_component(
            first_snapshot.renderers[0].component,
            ComponentDesc::MeshRenderer(edited),
        )
        .unwrap();
    material(&mut world, shader);
    world.record_offscreen(work).unwrap();
    let second_snapshot = snapshot(&mut world);
    let warm = adapt(&second_snapshot, &mut storage);
    let cold = adapt(&second_snapshot, &mut FrameStorage::uncached());
    let cold_block = &cold.frame.renderers[&RendererId(0)].block;
    assert_ne!(cold_block, &first_block, "the edit changes the block");
    assert_eq!(&warm.frame.renderers[&RendererId(0)].block, cold_block);
}

fn snapshot_strength_bits(snapshot: &GraphicsSnapshot) -> u32 {
    snapshot.renderers[0]
        .property_block
        .as_ref()
        .unwrap()
        .float("_Strength")
        .unwrap()
        .to_bits()
}

fn mapped_strength_bits(block: &worldrunner_render_program::layers::PropertyLayer) -> u32 {
    use worldrunner_render_program::properties::PropertyValue as MappedValue;

    match block.values.get("_Strength") {
        Some(MappedValue::Float(value)) => value.to_bits(),
        value => panic!("expected a mapped _Strength float, got {value:?}"),
    }
}

#[test]
fn signed_zero_block_edits_reach_fresh_and_recycled_frames() {
    use worldrunner_world_simulation::graphics::OffscreenWork;

    let mut world = world();
    let shader = shader(&mut world, "SignedZero");
    let mat = material(&mut world, shader);
    let settings = |value| MeshRenderer {
        material_count: 1,
        slot_materials: vec![Some(mat)],
        property_block: Some(strength_block(value)),
        ..MeshRenderer::default()
    };
    renderer_with(&mut world, (0, true), MESH, settings(2.0));
    let camera = camera(&mut world, Camera::default(), Vec3::ZERO, Quat::IDENTITY);
    let target = render_texture(&mut world, [8, 8]);
    let take = |world: &mut World| {
        world
            .record_offscreen(OffscreenWork::CameraRender { camera, target })
            .unwrap();
        snapshot(world)
    };
    let initial = take(&mut world);
    let handle = initial.renderers[0].component;
    let edit = |world: &mut World, value| {
        world
            .set_component(handle, ComponentDesc::MeshRenderer(settings(value)))
            .unwrap();
    };
    let mut storage = FrameStorage::default();
    let first = adapt(&initial, &mut storage);
    let id = RendererId(0);
    let first_revision = first.frame.renderers[&id].revision;
    assert_eq!(
        mapped_strength_bits(&first.frame.renderers[&id].block),
        2.0_f32.to_bits()
    );
    storage.recycle(first.frame, first.placements);

    edit(&mut world, 0.0);
    let held = take(&mut world);
    let changed = adapt(&held, &mut storage);
    assert_eq!(changed.report.renderer_remaps, 1);
    let positive = changed.frame.renderers[&id].block.clone();
    let revision = changed.frame.renderers[&id].revision;
    assert_ne!(revision, first_revision);
    assert_eq!(mapped_strength_bits(&positive), 0.0_f32.to_bits());
    storage.recycle(changed.frame, changed.placements);

    let unchanged = adapt(&take(&mut world), &mut storage);
    assert_eq!(unchanged.report.renderer_remaps, 0);
    assert_eq!(unchanged.report.renderers_reused, 1);
    assert_eq!(unchanged.frame.renderers[&id].revision, revision);
    assert_eq!(
        mapped_strength_bits(&unchanged.frame.renderers[&id].block),
        0.0_f32.to_bits()
    );
    storage.recycle(unchanged.frame, unchanged.placements);

    // Dirty the component twice before the next take so the endpoints compare equal.
    edit(&mut world, 1.0);
    edit(&mut world, -0.0);
    let current = take(&mut world);
    assert_eq!(snapshot_strength_bits(&held), 0.0_f32.to_bits());
    assert_eq!(snapshot_strength_bits(&current), (-0.0_f32).to_bits());
    let cold = adapt(&current, &mut FrameStorage::uncached());
    let expected = mapped_strength_bits(&cold.frame.renderers[&id].block);
    assert_eq!(expected, (-0.0_f32).to_bits());
    let warm = adapt(&current, &mut storage);
    let mapped = &warm.frame.renderers[&id];
    assert_eq!(mapped_strength_bits(&positive), 0.0_f32.to_bits());
    assert_eq!(
        mapped_strength_bits(&mapped.block),
        expected,
        "remaps={}, reuses={}, full {}->{}, content {}->{}, mapped {revision}->{}",
        warm.report.renderer_remaps,
        warm.report.renderers_reused,
        held.renderer_revisions[0],
        current.renderer_revisions[0],
        held.renderer_content_revisions[0],
        current.renderer_content_revisions[0],
        mapped.revision,
    );
    assert_ne!(mapped.revision, revision);
}
