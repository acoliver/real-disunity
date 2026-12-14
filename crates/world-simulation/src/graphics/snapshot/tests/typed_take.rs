//! Typed frame drain, presentation selection, and retained snapshot behavior.
use super::*;
use crate::graphics::{RendererSetError, check_renderer_sets};

struct Ui {
    shader: ShaderId,
    panel: MaterialId,
    buffer: ComputeBufferId,
}

/// A scene with a renderer in the frame's records and a UI panel material, its own shader and a
/// buffer it binds, none of which a record of the frame names.
fn scene_with_ui() -> (Scene, Ui) {
    let mut scene = Scene::new();
    let object = object(&mut scene.world);
    renderer(&mut scene.world, object, scene.material);
    let shader = scene
        .world
        .create_shader(WorldShader {
            name: "Ui".into(),
            source: None,
        })
        .unwrap();
    let panel = scene.world.create_material(shader).unwrap();
    let buffer = scene.world.create_compute_buffer(1, 4, 0).unwrap();
    scene
        .world
        .set_compute_buffer_data(buffer, 0, &[5; 4])
        .unwrap();
    scene
        .world
        .set_material_buffer(panel, "_Cells".into(), Some(buffer))
        .unwrap();
    (
        scene,
        Ui {
            shader,
            panel,
            buffer,
        },
    )
}

/// Records a blit that reads `source`, so a take that follows its destruction still lists it.
fn blit_from(scene: &mut Scene, source: RenderTextureId) {
    scene
        .world
        .record_offscreen(OffscreenWork::Blit {
            source: TextureRef::Render(source),
            target: TargetRef::Render(scene.target),
            material: None,
            pass: -1,
        })
        .unwrap();
}

fn take_ui(scene: &mut Scene, ui: &Ui) -> GraphicsSnapshot {
    GraphicsSnapshot::take_with_materials(&mut scene.world, [ui.panel]).unwrap()
}

/// Queues a frame and takes it with the presentation panel selected.
fn step(scene: &mut Scene, ui: &Ui) -> GraphicsSnapshot {
    scene.queue();
    check(scene, ui)
}

fn check(scene: &mut Scene, ui: &Ui) -> GraphicsSnapshot {
    let typed = take_ui(scene, ui);
    check_renderer_sets(&typed).unwrap();
    typed
}

#[test]
fn ui_selection_is_in_the_take_with_its_shader_and_buffer() {
    let (mut scene, ui) = scene_with_ui();
    let typed = step(&mut scene, &ui);
    assert!(typed.materials.contains_key(&ui.panel));
    assert!(typed.materials.contains_key(&scene.material));
    assert!(typed.shaders.contains_key(&ui.shader));
    assert_eq!(typed.compute_buffers[&ui.buffer].contents[..], [5; 4]);
    assert_eq!(typed.work.len(), 1);
    assert_eq!(typed.renderers.len(), 1);
}

#[test]
fn a_take_with_materials_equals_a_take_that_includes_them() {
    let (mut scene, ui) = scene_with_ui();
    // A world's handles name the world, so both takes come from one scene and drain equal frames.
    scene.queue();
    let mut plain = GraphicsSnapshot::take(&mut scene.world).unwrap();
    plain.include_materials(&scene.world, [ui.panel]);
    scene.queue();
    let typed = take_ui(&mut scene, &ui);
    assert_eq!(typed, plain);
}

#[test]
fn an_idle_take_with_materials_carries_the_global_state_and_environment() {
    let (mut scene, ui) = scene_with_ui();
    let idle = check(&mut scene, &ui);
    assert!(idle.work.is_empty() && idle.record_sets.is_empty());
    assert!(idle.materials.contains_key(&ui.panel));
    assert!(idle.shaders.contains_key(&ui.shader));
    assert!(idle.compute_buffers.contains_key(&ui.buffer));
    assert_eq!(
        *idle.global,
        Some(scene.world.global_shader_state().clone())
    );
    assert_eq!(*idle.environment, scene.world.live_environment());
    assert!(idle.renderers.is_empty(), "no work reaches no renderers");

    let nothing = GraphicsSnapshot::take_with_materials(&mut scene.world, []).unwrap();
    assert!(nothing.materials.is_empty() && nothing.global.is_none());
}

fn idle_take(scene: &mut Scene, panel: Option<MaterialId>) -> GraphicsSnapshot {
    let typed = GraphicsSnapshot::take_with_materials(&mut scene.world, panel).unwrap();
    assert!(typed.work.is_empty() && typed.record_sets.is_empty());
    typed
}

#[test]
fn idle_ui_take_updates_buffer_bytes_without_a_material_edit() {
    let (mut scene, ui) = scene_with_ui();
    let panel = Some(ui.panel);
    let first = idle_take(&mut scene, panel);
    let held_typed = take_ui(&mut scene, &ui);
    assert_eq!(first, held_typed);

    let unselected = GraphicsSnapshot::take_with_materials(&mut scene.world, []).unwrap();
    assert!(unselected.compute_buffers.is_empty());
    let same = idle_take(&mut scene, panel);
    assert_eq!(first.compute_buffers, same.compute_buffers);
    assert_eq!(
        first.compute_buffers[&ui.buffer].contents.as_ptr(),
        same.compute_buffers[&ui.buffer].contents.as_ptr()
    );

    scene
        .world
        .set_compute_buffer_data(ui.buffer, 0, &[9; 4])
        .unwrap();
    let changed = idle_take(&mut scene, panel);
    let same_changed = idle_take(&mut scene, panel);
    assert_eq!(first.materials, changed.materials);
    assert_eq!(changed.compute_buffers[&ui.buffer].contents[..], [9; 4]);
    assert_eq!(
        changed.compute_buffers[&ui.buffer].generation,
        first.compute_buffers[&ui.buffer].generation + 1
    );
    assert_eq!(changed.compute_buffers, same_changed.compute_buffers);
    assert_eq!(
        changed.compute_buffers[&ui.buffer].contents.as_ptr(),
        same_changed.compute_buffers[&ui.buffer].contents.as_ptr()
    );
    assert_eq!(first.compute_buffers[&ui.buffer].contents[..], [5; 4]);
    assert_eq!(held_typed.compute_buffers[&ui.buffer].contents[..], [5; 4]);
}

#[test]
fn idle_ui_take_drops_a_destroyed_buffer_without_editing_its_material() {
    let (mut scene, ui) = scene_with_ui();
    let panel = Some(ui.panel);
    let first = idle_take(&mut scene, panel);

    scene.world.destroy_compute_buffer(ui.buffer).unwrap();
    let gone = idle_take(&mut scene, panel);
    let still_gone = idle_take(&mut scene, panel);
    assert!(gone.compute_buffers.is_empty());
    assert!(still_gone.compute_buffers.is_empty());
    assert_eq!(first.materials, gone.materials);
    assert_eq!(
        gone.materials[&ui.panel].buffers,
        [("_Cells".to_owned(), ui.buffer)]
    );
    assert_eq!(first.compute_buffers[&ui.buffer].contents[..], [5; 4]);
}

#[test]
fn idle_ui_take_removes_and_restores_a_live_buffer_as_the_panel_leaves_and_returns() {
    let (mut scene, ui) = scene_with_ui();
    let panel = Some(ui.panel);
    let first = idle_take(&mut scene, panel);
    let removed = idle_take(&mut scene, None);
    assert!(removed.compute_buffers.is_empty());
    assert!(scene.world.compute_buffer(ui.buffer).is_ok());

    let typed = take_ui(&mut scene, &ui);
    assert_eq!(typed.compute_buffers[&ui.buffer].contents[..], [5; 4]);
    let still_removed = idle_take(&mut scene, None);
    assert!(still_removed.compute_buffers.is_empty());

    let returned = idle_take(&mut scene, panel);
    assert_eq!(returned, first);
    assert_eq!(first.compute_buffers[&ui.buffer].contents[..], [5; 4]);
    assert!(removed.compute_buffers.is_empty());
}

#[test]
fn idle_ui_take_delivers_a_buffer_after_an_unselected_take() {
    let (mut scene, ui) = scene_with_ui();
    let empty = idle_take(&mut scene, None);
    let selected = idle_take(&mut scene, Some(ui.panel));
    assert_eq!(selected.compute_buffers[&ui.buffer].contents[..], [5; 4]);
    assert!(empty.compute_buffers.is_empty());
}

#[test]
fn typed_takes_follow_live_scene_and_presentation_edits() {
    let (mut scene, ui) = scene_with_ui();
    step(&mut scene, &ui);
    step(&mut scene, &ui);
    check(&mut scene, &ui);

    scene.change_material();
    let edited = step(&mut scene, &ui);
    assert_eq!(
        edited.materials[&scene.material]
            .properties
            .float("_Strength"),
        Some(2.0)
    );

    scene
        .world
        .edit_material(
            ui.panel,
            MaterialEdit::Property(PropertyValue::Float("_Panel".into(), 3.0)),
        )
        .unwrap();
    let panel_edit = step(&mut scene, &ui);
    assert_eq!(
        panel_edit.materials[&ui.panel].properties.float("_Panel"),
        Some(3.0)
    );

    scene
        .world
        .set_compute_buffer_data(ui.buffer, 0, &[9; 4])
        .unwrap();
    assert_eq!(
        step(&mut scene, &ui).compute_buffers[&ui.buffer].contents[..],
        [9; 4]
    );

    let other_shader = scene
        .world
        .create_shader(WorldShader {
            name: "Other".into(),
            source: None,
        })
        .unwrap();
    scene
        .world
        .edit_material(ui.panel, MaterialEdit::Shader(other_shader))
        .unwrap();
    let swapped = step(&mut scene, &ui);
    assert!(swapped.shaders.contains_key(&other_shader));
    assert_eq!(swapped.materials[&ui.panel].shader, other_shader);

    let more = object(&mut scene.world);
    renderer(&mut scene.world, more, scene.material);
    assert_eq!(step(&mut scene, &ui).renderers.len(), 2);

    let extra = texture(&mut scene.world);
    assert!(step(&mut scene, &ui).render_textures.contains_key(&extra));
    blit_from(&mut scene, extra);
    scene.world.destroy_render_texture(extra).unwrap();
    assert!(step(&mut scene, &ui).render_textures.contains_key(&extra));
    assert!(!step(&mut scene, &ui).render_textures.contains_key(&extra));

    scene.world.destroy_material(ui.panel).unwrap();
    let gone = step(&mut scene, &ui);
    assert!(!gone.materials.contains_key(&ui.panel));
    assert!(gone.materials.contains_key(&scene.material));
}

#[test]
fn a_retained_take_keeps_its_values_when_the_scene_changes_afterwards() {
    let (mut scene, ui) = scene_with_ui();
    let first = step(&mut scene, &ui);
    let kept = first.clone();

    scene.change_material();
    scene
        .world
        .set_compute_buffer_data(ui.buffer, 0, &[8; 4])
        .unwrap();
    scene
        .world
        .edit_material(
            ui.panel,
            MaterialEdit::Property(PropertyValue::Float("_Panel".into(), 4.0)),
        )
        .unwrap();
    let moved = object(&mut scene.world);
    renderer(&mut scene.world, moved, scene.material);
    move_to(&mut scene.world, scene.camera_object, Vec3::X);
    let second = step(&mut scene, &ui);
    scene.world.destroy_material(ui.panel).unwrap();
    let third = step(&mut scene, &ui);

    assert_eq!(first, kept);
    assert_eq!(
        first.materials[&scene.material]
            .properties
            .float("_Strength"),
        None
    );
    assert_eq!(first.compute_buffers[&ui.buffer].contents[..], [5; 4]);
    assert_eq!(first.renderers.len(), 1);
    assert_eq!(
        first.cameras[&scene.camera].world_matrix[12].to_bits(),
        0.0_f32.to_bits()
    );
    assert_ne!(second, first);
    assert_eq!(second.compute_buffers[&ui.buffer].contents[..], [8; 4]);
    assert_eq!(second.renderers.len(), 2);
    assert!(!third.materials.contains_key(&ui.panel));
    assert!(second.materials.contains_key(&ui.panel));
}

#[test]
fn each_work_item_drains_in_exactly_one_take() {
    let (mut scene, ui) = scene_with_ui();
    scene.queue();
    scene.queue();
    let first = take_ui(&mut scene, &ui);
    assert_eq!(first.work.len(), 2);
    assert_eq!(first.record_sets.len(), 2);

    let second = take_ui(&mut scene, &ui);
    assert!(second.work.is_empty() && second.record_sets.is_empty());

    let target = scene.target;
    blit_from(&mut scene, target);
    scene.queue();
    let third = take_ui(&mut scene, &ui);
    assert_eq!(third.work.len(), 2);
    assert!(matches!(third.work[0], OffscreenWork::Blit { .. }));
    assert!(matches!(third.work[1], OffscreenWork::CameraRender { .. }));
    assert_eq!(third.record_sets.keys().copied().collect::<Vec<_>>(), [1]);
    assert!(take_ui(&mut scene, &ui).work.is_empty());
}

#[test]
fn a_retired_render_texture_is_listed_once() {
    let (mut scene, ui) = scene_with_ui();
    let extra = texture(&mut scene.world);
    assert!(step(&mut scene, &ui).render_textures.contains_key(&extra));
    blit_from(&mut scene, extra);
    scene.world.destroy_render_texture(extra).unwrap();
    assert!(step(&mut scene, &ui).render_textures.contains_key(&extra));
    assert!(!step(&mut scene, &ui).render_textures.contains_key(&extra));
    assert!(!check(&mut scene, &ui).render_textures.contains_key(&extra));
}

#[test]
fn renderer_sets_and_records_a_take_names_are_in_range_and_a_bad_one_is_refused() {
    let (mut scene, ui) = scene_with_ui();
    let taken = step(&mut scene, &ui);
    assert_eq!(check_renderer_sets(&taken), Ok(()));

    let mut outside = taken.clone();
    outside.renderer_sets.make_mut()[0].push(7);
    assert_eq!(
        check_renderer_sets(&outside),
        Err(RendererSetError::RendererOutOfRange(7))
    );

    let mut stray = taken.clone();
    stray.record_sets.make_mut().insert(5, 0);
    assert_eq!(
        check_renderer_sets(&stray),
        Err(RendererSetError::InvalidRecordSet { work: 5, set: 0 })
    );

    let mut wrong_record = taken.clone();
    wrong_record.work.make_mut()[0] = OffscreenWork::DisableScissor;
    assert_eq!(
        check_renderer_sets(&wrong_record),
        Err(RendererSetError::InvalidRecordSet { work: 0, set: 0 })
    );

    let mut unlisted = taken;
    unlisted.record_sets.make_mut().insert(0, 9);
    assert_eq!(
        check_renderer_sets(&unlisted),
        Err(RendererSetError::InvalidRecordSet { work: 0, set: 9 })
    );
}

#[test]
fn an_unchanged_scene_shares_its_sections_between_takes_and_an_edit_copies_only_that_one() {
    let (mut scene, ui) = scene_with_ui();
    let first = step(&mut scene, &ui);
    let same = step(&mut scene, &ui);
    assert!(first.renderers.ptr_eq(&same.renderers));
    assert!(first.cameras.ptr_eq(&same.cameras));
    // Adding the panel's material writes to the materials section, which a take shares with its
    // retained copy, so the sections the selection leaves alone are the ones that stay shared.
    scene.queue();
    let plain = GraphicsSnapshot::take(&mut scene.world).unwrap();
    scene.queue();
    let plain_again = GraphicsSnapshot::take(&mut scene.world).unwrap();
    assert!(plain.materials.ptr_eq(&plain_again.materials));

    scene.change_material();
    scene.queue();
    let edited = GraphicsSnapshot::take(&mut scene.world).unwrap();
    assert!(!plain.materials.ptr_eq(&edited.materials));
    assert!(plain.renderers.ptr_eq(&edited.renderers));
    assert_eq!(
        plain.materials[&scene.material]
            .properties
            .float("_Strength"),
        None
    );
}

#[test]
fn idle_selection_controls_globals_as_they_are_edited() {
    let (mut scene, ui) = scene_with_ui();
    let mut previous: Option<GraphicsSnapshot> = None;
    for (write, expected) in [
        (Some(3.0), Some(3.0)),
        (Some(7.0), Some(7.0)),
        (None, Some(7.0)),
        (None, None),
        (None, Some(7.0)),
    ] {
        if let Some(value) = write {
            scene
                .world
                .set_global_property(PropertyValue::Float("_Gain".into(), value))
                .unwrap();
        }
        let taken = idle_take(&mut scene, expected.map(|_| ui.panel));
        assert_eq!(
            taken
                .global
                .as_ref()
                .and_then(|global| global.properties.float("_Gain")),
            expected
        );
        if write.is_none()
            && expected.is_some()
            && let Some(previous) = &previous
            && previous.global.is_some()
        {
            assert!(taken.global.ptr_eq(&previous.global));
        }
        previous = Some(taken);
    }
}
