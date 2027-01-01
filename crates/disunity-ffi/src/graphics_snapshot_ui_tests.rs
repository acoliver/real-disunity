use super::*;
use worldrunner_world_simulation::graphics::{
    ComputeBufferId, ShaderId, ShaderSource, WorldShader,
};
use worldrunner_world_simulation::ui::presentation::{
    UiDraw, UiDrawKind, UiMaterial, UiPresentation,
};

fn draw(material: Option<UiMaterial>) -> UiDraw {
    UiDraw {
        canvas_camera: None,
        kind: UiDrawKind::Graphic,
        depth_test: false,
        triangle_uv: None,
        corners: [[0.; 3]; 4],
        uv_rect: [0., 0., 1., 1.],
        color: [1.; 4],
        desaturation: 0.,
        gamma: 1.0,
        distance_field: None,
        corner_colors: None,
        extra_uv: Default::default(),
        texture: None,
        material,
        sorting_layer: 0,
        sorting_order: 0,
        hierarchy_order: 0,
        pop_of: None,
        clip_rect: [0; 4],
    }
}

#[test]
fn graphics_observers_preserve_the_prepared_frame() {
    let world = crate::store::create_world(&mut crate::lock_store()).unwrap();
    let mut request = crate::presentation::DisunityPrepareFromBase {
        revision: 1,
        viewport_width: 32,
        viewport_height: 24,
        glyph_floor: 12,
        ..Default::default()
    };
    let mut header = crate::presentation::DisunityPresentation::default();
    let mut prepare = || {
        assert_eq!(
            unsafe {
                crate::presentation::disunity_presentation_prepare_from_base(
                    world,
                    &mut request,
                    &mut header,
                )
            }
            .code,
            0
        );
        (request.status, request.token)
    };
    let (status, token) = prepare();
    assert_eq!(status, 0);
    assert_ne!(token, 0);

    let mut same = || assert_eq!(prepare(), (1, token));
    assert_eq!(disunity_profile_graphics_update(world, 77).code, 0);
    same();
    assert_eq!(disunity_profile_graphics_report(world).code, 0);
    same();
    assert!(take_graphics_snapshot(world).unwrap().work.is_empty());
    same();
    stop_profile();
    crate::store::destroy_world(&mut crate::lock_store(), world).unwrap();
}

#[test]
fn authored_world_change_invalidates_the_prepared_frame() {
    use worldrunner_world_simulation::ObjectDesc;

    let world = crate::store::create_world(&mut crate::lock_store()).unwrap();
    let mut request = crate::presentation::DisunityPrepareFromBase {
        revision: 1,
        viewport_width: 32,
        viewport_height: 24,
        glyph_floor: 12,
        ..Default::default()
    };
    let mut header = crate::presentation::DisunityPresentation::default();
    assert_eq!(
        unsafe {
            crate::presentation::disunity_presentation_prepare_from_base(
                world,
                &mut request,
                &mut header,
            )
        }
        .code,
        0
    );
    crate::store::lock_store()
        .session_mut(world)
        .unwrap()
        .native
        .create_object(ObjectDesc::default())
        .unwrap();
    assert_eq!(
        unsafe {
            crate::presentation::disunity_presentation_prepare_from_base(
                world,
                &mut request,
                &mut header,
            )
        }
        .code,
        0
    );
    assert_eq!(request.status, 2);
    crate::store::destroy_world(&mut crate::lock_store(), world).unwrap();
}

#[test]
fn idle_scheduler_work_preserves_a_prepared_frame() {
    let world = crate::store::create_world(&mut crate::lock_store()).unwrap();
    let mut request = crate::presentation::DisunityPrepareFromBase {
        revision: 1,
        viewport_width: 32,
        viewport_height: 24,
        glyph_floor: 12,
        ..Default::default()
    };
    let mut header = crate::presentation::DisunityPresentation::default();
    assert_eq!(
        unsafe {
            crate::presentation::disunity_presentation_prepare_from_base(
                world,
                &mut request,
                &mut header,
            )
        }
        .code,
        0
    );
    let token = request.token;
    let mut advance = crate::scheduling::DisunityAdvance::default();
    assert_eq!(
        unsafe { crate::scheduling::disunity_world_advance(world, 1, 60, &mut advance) }.code,
        0
    );
    let (mut keys, mut axis) = (u32::MAX, f32::NAN);
    assert_eq!(
        unsafe { crate::input::disunity_input_read(world, 0, 0, &mut keys, &mut axis) }.code,
        0
    );
    assert_eq!((keys, axis), (0, 0.0));
    assert_eq!(
        unsafe {
            crate::presentation::disunity_presentation_prepare_from_base(
                world,
                &mut request,
                &mut header,
            )
        }
        .code,
        0
    );
    assert_eq!((request.status, request.token), (1, token));
    crate::store::destroy_world(&mut crate::lock_store(), world).unwrap();
}

#[test]
fn scheduler_error_invalidates_a_prepared_frame_without_writing_output() {
    let world = crate::store::create_world(&mut crate::lock_store()).unwrap();
    let mut request = crate::presentation::DisunityPrepareFromBase {
        revision: 1,
        viewport_width: 32,
        viewport_height: 24,
        glyph_floor: 12,
        ..Default::default()
    };
    let mut header = crate::presentation::DisunityPresentation::default();
    assert_eq!(
        unsafe {
            crate::presentation::disunity_presentation_prepare_from_base(
                world,
                &mut request,
                &mut header,
            )
        }
        .code,
        0
    );
    let mut output = crate::scheduling::DisunityAdvance {
        frame: 991,
        ..Default::default()
    };
    assert_ne!(
        unsafe { crate::scheduling::disunity_world_advance(world, 1, 0, &mut output) }.code,
        0
    );
    assert_eq!(output.frame, 991);
    assert_eq!(
        unsafe {
            crate::presentation::disunity_presentation_prepare_from_base(
                world,
                &mut request,
                &mut header,
            )
        }
        .code,
        0
    );
    assert_eq!(request.status, 0);
    crate::store::destroy_world(&mut crate::lock_store(), world).unwrap();
}

#[test]
fn the_snapshot_names_the_materials_and_shaders_of_the_ui_draws() {
    let world = crate::store::create_world(&mut crate::lock_store()).unwrap();
    let (shader, material) = {
        let mut store = crate::lock_store();
        let session = store.session_mut(world).unwrap();
        let shader = session
            .native
            .create_shader(WorldShader {
                name: "Game/Panel".into(),
                source: Some(ShaderSource {
                    file: "panel.assets".into(),
                    path_id: 1,
                }),
            })
            .unwrap();
        let material = session.native.create_material(shader).unwrap();
        let drawn = UiMaterial {
            id: material,
            generation: 1,
        };
        session.ui_presentation = Some(
            UiPresentation {
                draws: vec![draw(Some(drawn)), draw(None)],
                ..UiPresentation::default()
            }
            .into(),
        );
        (shader, material)
    };

    let snapshot = take_graphics_snapshot(world).unwrap();

    assert!(snapshot.work.is_empty());
    assert_eq!(snapshot.shaders[&shader].name, "Game/Panel");
    assert!(snapshot.materials.contains_key(&material));
    assert!(snapshot.global.is_some());
    crate::store::destroy_world(&mut crate::lock_store(), world).unwrap();
}

#[test]
fn a_snapshot_without_ui_draws_that_name_a_material_takes_none() {
    let world = crate::store::create_world(&mut crate::lock_store()).unwrap();
    crate::lock_store()
        .session_mut(world)
        .unwrap()
        .ui_presentation = Some(
        UiPresentation {
            draws: vec![draw(None)],
            ..UiPresentation::default()
        }
        .into(),
    );

    let snapshot = take_graphics_snapshot(world).unwrap();

    assert!(snapshot.materials.is_empty() && snapshot.shaders.is_empty());
    assert!(snapshot.global.is_none());
    crate::store::destroy_world(&mut crate::lock_store(), world).unwrap();
}

/// A shader, a compute buffer bound to a material of it, and a UI draw that names the material.
fn ui_scene_with_buffer(world: u64) -> (super::MaterialId, ShaderId, ComputeBufferId) {
    let mut store = crate::lock_store();
    let session = store.session_mut(world).unwrap();
    let shader = session
        .native
        .create_shader(WorldShader {
            name: "Game/Panel".into(),
            source: Some(ShaderSource {
                file: "panel.assets".into(),
                path_id: 1,
            }),
        })
        .unwrap();
    let buffer = session.native.create_compute_buffer(4, 4, 0).unwrap();
    let material = session.native.create_material(shader).unwrap();
    session
        .native
        .set_material_buffer(material, "_Data".into(), Some(buffer))
        .unwrap();
    session.ui_presentation = Some(
        UiPresentation {
            draws: vec![draw(Some(UiMaterial {
                id: material,
                generation: 1,
            }))],
            ..UiPresentation::default()
        }
        .into(),
    );
    (material, shader, buffer)
}

#[test]
fn the_typed_take_names_the_buffers_bound_to_ui_materials() {
    let world = crate::store::create_world(&mut crate::lock_store()).unwrap();
    let (material, shader, buffer) = ui_scene_with_buffer(world);
    let taken = take_graphics_snapshot(world).unwrap();

    assert_eq!(taken.materials[&material].shader, shader);
    assert_eq!(taken.shaders[&shader].name, "Game/Panel");
    assert_eq!(
        taken.materials[&material].buffers,
        [(String::from("_Data"), buffer)]
    );
    assert_eq!(taken.compute_buffers[&buffer].contents[..], [0; 16]);
    crate::store::destroy_world(&mut crate::lock_store(), world).unwrap();
}
