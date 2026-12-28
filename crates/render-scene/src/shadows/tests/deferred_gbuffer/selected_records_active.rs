use super::selected_records::{SelectedSource as ActiveSource, selected_frame as selected};
use super::*;
use crate::draw::DrawError;
use crate::object::{
    GameMaterialInputUpdate, GameMaterialPrograms, GroupData, GroupDraw, InstanceGroup,
};
use parking_lot::Mutex;
use std::sync::Arc;

fn active_renderer(context: &GpuContext, source: Arc<ActiveSource>) -> ShadowedScene {
    let mut programs = GameMaterialPrograms::default();
    programs.register(super::groups::group_program());
    super::selected_records::selected_renderer(context, source, &programs)
}

fn pixels(renderer: &mut ShadowedScene, context: &GpuContext) -> Vec<[u8; 4]> {
    frame(renderer, context);
    super::read_rgba8(context, &renderer.scene_mut().gbuffer_texture(0).unwrap())
}

fn chosen(id: u64, color: [f32; 4]) -> InstanceGroup {
    super::group_behavior::group(
        id,
        color,
        0.0,
        [glam::Vec3::splat(-0.3), glam::Vec3::splat(0.3)],
    )
}

#[test]
fn refused_sourced_records_keep_the_selected_frame_and_next_good_frame_draws() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = context();
    let source = Arc::new(ActiveSource(Mutex::new(selected(vec![chosen(
        101,
        [1.0, 0.0, 0.0, 1.0],
    )]))));
    let mut renderer = active_renderer(&context, source.clone());
    assert!(pixels(&mut renderer, &context).contains(&[255, 0, 0, 255]));
    let active = renderer.scene_mut().selected_declared_frame().unwrap();
    let original_record_group = renderer
        .scene_mut()
        .declared_group_identity_for_test(101)
        .unwrap();
    let mut invalid = selected(vec![chosen(102, [0.0, 1.0, 0.0, 1.0])]);
    invalid.groups[0].choice = 12;
    *source.0.lock() = invalid;
    let refused = OffscreenTarget::new(context.device(), view().viewport()).unwrap();
    let mut scheduler = crate::compositor::FrameRenderer::new(context.device());
    let error = render_target(&mut renderer, &mut scheduler, &context, &view(), &refused)
        .expect_err("unregistered choice must be refused");
    assert!(error.to_string().contains("group 102"), "{error}");
    assert!(Arc::ptr_eq(
        &active,
        &renderer.scene_mut().selected_declared_frame().unwrap()
    ));
    *source.0.lock() = selected(vec![chosen(101, [1.0, 0.0, 0.0, 1.0])]);
    assert!(pixels(&mut renderer, &context).contains(&[255, 0, 0, 255]));
    assert_eq!(
        Some(original_record_group),
        renderer.scene_mut().declared_group_identity_for_test(101),
        "refusal retains the original record buffer",
    );
    *source.0.lock() = selected(vec![chosen(101, [0.0, 0.0, 1.0, 1.0])]);
    assert!(pixels(&mut renderer, &context).contains(&[0, 0, 255, 255]));
}

#[test]
fn held_selected_frame_keeps_its_records_after_the_source_changes() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = context();
    let first = chosen(111, [1.0, 0.0, 0.0, 1.0]);
    let source = Arc::new(ActiveSource(Mutex::new(selected(vec![first.clone()]))));
    let mut renderer = active_renderer(&context, source.clone());
    assert!(pixels(&mut renderer, &context).contains(&[255, 0, 0, 255]));
    let held = renderer.scene_mut().selected_declared_frame().unwrap();
    *source.0.lock() = selected(vec![chosen(112, [0.0, 1.0, 0.0, 1.0])]);
    assert!(pixels(&mut renderer, &context).contains(&[0, 255, 0, 255]));
    assert_eq!(held.groups.len(), 1);
    assert_eq!(held.groups[0].id, first.id);
    let crate::object::GroupData::Records(held_records) = &held.groups[0].data else {
        panic!("held source group retains records");
    };
    let crate::object::GroupData::Records(first_records) = first.data else {
        panic!("expected records in the original group");
    };
    assert_eq!(held_records.as_ref(), first_records.as_ref());
}

#[test]
fn held_selected_frame_submits_red_pixels_after_the_source_changes_to_green() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = context();
    let source = Arc::new(ActiveSource(Mutex::new(selected(vec![chosen(
        111,
        [1.0, 0.0, 0.0, 1.0],
    )]))));
    let mut renderer = active_renderer(&context, source.clone());
    let target = OffscreenTarget::new(context.device(), view().viewport()).unwrap();
    let mut scheduler = crate::compositor::FrameRenderer::new(context.device());
    let color = target.color_attachment();
    let depth = target.depth_attachment();
    let prepared = context
        .submission()
        .prepare(context.device(), |encoder, _| {
            renderer.encode_with(
                &context,
                &view(),
                crate::compositor::ColorDepth {
                    color: &color,
                    depth: &depth,
                },
                encoder,
                &mut scheduler,
            )
        })
        .map_err(worldrunner_render_gpu::submission::PrepareError::into_error)
        .unwrap();
    let texture = renderer.scene_mut().gbuffer_texture(0).unwrap();
    *source.0.lock() = selected(vec![chosen(112, [0.0, 1.0, 0.0, 1.0])]);
    prepared.submit().unwrap().index().unwrap();
    assert!(read_rgba8(&context, &texture).contains(&[255, 0, 0, 255]));
    assert!(pixels(&mut renderer, &context).contains(&[0, 255, 0, 255]));
}

fn assert_sourced_update_refused(
    renderer: &mut ShadowedScene,
    context: &GpuContext,
    update: &GameMaterialInputUpdate,
) {
    let active = renderer.scene_mut().selected_declared_frame().unwrap();
    let result = renderer
        .scene_mut()
        .update_game_material_inputs(0, std::slice::from_ref(update));
    assert!(
        matches!(
            result,
            Err(DrawError::GameProgram(
                crate::object::prepared::GameProgramError::SourcedGroupUpdate { group: 121 }
            ))
        ),
        "{result:?}"
    );
    assert!(Arc::ptr_eq(
        &active,
        &renderer.scene_mut().selected_declared_frame().unwrap()
    ));
    assert!(pixels(renderer, context).contains(&[255, 0, 0, 255]));
}

#[test]
fn sourced_group_updates_are_refused_without_replacing_the_frame() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = context();
    let source = Arc::new(ActiveSource(Mutex::new(selected(vec![chosen(
        121,
        [1.0, 0.0, 0.0, 1.0],
    )]))));
    let mut renderer = active_renderer(&context, source);
    assert!(pixels(&mut renderer, &context).contains(&[255, 0, 0, 255]));
    let GroupData::Records(bytes) = chosen(121, [0.0, 1.0, 0.0, 1.0]).data else {
        panic!("records program must use records data");
    };
    let updates = [
        GameMaterialInputUpdate::GroupRecords { group: 121, bytes },
        GameMaterialInputUpdate::SelectDraw {
            group: 121,
            draw: GroupDraw {
                material: 1,
                mesh: 1,
                level: 0,
                indices: 0..3,
                winding: crate::object::Winding::Ordinary,
            },
        },
    ];
    let unknown = GameMaterialInputUpdate::GroupRecords {
        group: 999,
        bytes: Arc::from([0_u8; 32]),
    };
    let unknown_result = renderer
        .scene_mut()
        .update_game_material_inputs(0, std::slice::from_ref(&unknown));
    assert!(
        matches!(
            unknown_result,
            Err(DrawError::GameProgram(
                crate::object::prepared::GameProgramError::SourcedGroupUpdate { group: 999 }
            ))
        ),
        "sourced refusal precedes group lookup: {unknown_result:?}"
    );
    for update in &updates {
        assert_sourced_update_refused(&mut renderer, &context, update);
    }
}
