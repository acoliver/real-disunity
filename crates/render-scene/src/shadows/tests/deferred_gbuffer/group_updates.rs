//! Record and draw updates of registered instance groups, which the next submitted frame shows.
use super::group_behavior::group;
use super::groups::group_program;
use super::*;
use crate::compositor::ColorDepth;
use crate::draw::DrawError;
use crate::object::prepared::GameProgramError;
use crate::object::{GameMaterialInputUpdate, GroupDraw};
use worldrunner_render_gpu::submission::PrepareError;

const LEFT: u64 = 41;
const RIGHT: u64 = 42;
const OLD_LEFT: [u8; 4] = [204, 102, 51, 255];
const OLD_RIGHT: [u8; 4] = [102, 204, 51, 255];
const NEW: [u8; 4] = [51, 102, 204, 255];

fn bounds() -> [glam::Vec3; 2] {
    [glam::Vec3::splat(-2.0), glam::Vec3::splat(2.0)]
}

/// The left group's records in the new colour, at its old place.
fn new_records() -> std::sync::Arc<[u8]> {
    let selected = group(LEFT, [0.2, 0.4, 0.8, 1.0], -0.55, bounds());
    let crate::object::GroupData::Records(bytes) = selected.data else {
        unreachable!();
    };
    bytes
}

fn records(group: u64) -> GameMaterialInputUpdate {
    GameMaterialInputUpdate::GroupRecords {
        group,
        bytes: new_records(),
    }
}

/// Selects the first triangle of the group's quad.
fn half_draw() -> GroupDraw {
    GroupDraw {
        material: 1,
        mesh: 1,
        level: 0,
        indices: 0..3,
        winding: crate::object::Winding::Ordinary,
    }
}

fn select(draw: GroupDraw) -> GameMaterialInputUpdate {
    GameMaterialInputUpdate::SelectDraw { group: LEFT, draw }
}

fn empty_scene() -> RenderScene {
    super::super::declared_casters::declared_scene_without_declared_placements()
}

fn two_groups(context: &GpuContext) -> ShadowedScene {
    let mut programs = GameMaterialPrograms::default();
    programs.register(group_program());
    for (id, colour, offset) in [
        (LEFT, [0.8, 0.4, 0.2, 1.0], -0.55),
        (RIGHT, [0.4, 0.8, 0.2, 1.0], 0.55),
    ] {
        programs
            .register_group(group(id, colour, offset, bounds()))
            .unwrap();
    }
    let mut renderer = shadowed(context, &empty_scene(), settings()).unwrap();
    renderer
        .scene_mut()
        .set_game_material_programs(&programs)
        .unwrap();
    renderer.scene_mut().set_deferred_route(Some(route()));
    renderer
}

fn update(renderer: &mut ShadowedScene, updates: &[GameMaterialInputUpdate]) {
    renderer
        .scene_mut()
        .update_game_material_inputs(0, updates)
        .unwrap();
}

fn target_pixels(renderer: &mut ShadowedScene, context: &GpuContext) -> Vec<[u8; 4]> {
    let texture = renderer.scene_mut().gbuffer_texture(0).unwrap();
    read_rgba8(context, &texture)
}

fn drawn(renderer: &mut ShadowedScene, context: &GpuContext) -> Vec<[u8; 4]> {
    frame(renderer, context);
    target_pixels(renderer, context)
}

fn count(pixels: &[[u8; 4]], colour: [u8; 4]) -> usize {
    pixels.iter().filter(|pixel| **pixel == colour).count()
}

/// The pixels of a frame and the bytes it uploaded through staging.
fn measured(renderer: &mut ShadowedScene, context: &GpuContext) -> (Vec<[u8; 4]>, u64) {
    let uploaded = || context.submission().upload_staging().uploaded_bytes;
    let before = uploaded();
    frame(renderer, context);
    let bytes = uploaded() - before;
    (target_pixels(renderer, context), bytes)
}

fn cancelled_frame(renderer: &mut ShadowedScene, context: &GpuContext) {
    let target = OffscreenTarget::new(context.device(), view().viewport()).unwrap();
    let mut scheduler = lit_scheduler(context);
    let color = target.color_attachment();
    let depth = target.depth_attachment();
    let prepared = context
        .submission()
        .prepare(context.device(), |encoder, _| {
            let attachments = ColorDepth {
                color: &color,
                depth: &depth,
            };
            renderer.encode_with(context, &view(), attachments, encoder, &mut scheduler)
        })
        .map_err(PrepareError::into_error)
        .unwrap();
    drop(prepared);
}

#[test]
fn replaced_records_change_only_their_group_and_upload_only_their_bytes() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = context();
    let mut renderer = two_groups(&context);
    frame(&mut renderer, &context);
    let (old, unchanged) = measured(&mut renderer, &context);
    let census = context.submission().census().snapshot().total();
    update(&mut renderer, &[records(LEFT)]);
    let (new, changed) = measured(&mut renderer, &context);
    assert!(count(&old, OLD_LEFT) > 0);
    assert_eq!(count(&new, NEW), count(&old, OLD_LEFT));
    assert_eq!(count(&new, OLD_LEFT), 0);
    assert_eq!(count(&new, OLD_RIGHT), count(&old, OLD_RIGHT));
    assert_eq!(changed - unchanged, new_records().len() as u64);
    assert_eq!(context.submission().census().snapshot().total(), census);
}

#[test]
fn a_cancelled_frame_publishes_nothing_and_the_next_frame_shows_the_change() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = context();
    let mut renderer = two_groups(&context);
    let old = drawn(&mut renderer, &context);
    update(&mut renderer, &[records(LEFT), select(half_draw())]);
    cancelled_frame(&mut renderer, &context);
    assert_eq!(target_pixels(&mut renderer, &context), old);
    let new = drawn(&mut renderer, &context);
    assert!(count(&new, NEW) > 0, "the change is still owed");
    assert!(count(&new, NEW) < count(&old, OLD_LEFT));
}

#[test]
fn a_selected_draw_changes_the_pixels_without_uploading_records() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = context();
    let mut renderer = two_groups(&context);
    frame(&mut renderer, &context);
    let (old, unchanged) = measured(&mut renderer, &context);
    update(&mut renderer, &[select(half_draw())]);
    let (new, changed) = measured(&mut renderer, &context);
    assert!(count(&new, OLD_LEFT) > 0);
    assert!(count(&new, OLD_LEFT) < count(&old, OLD_LEFT));
    assert_eq!(count(&new, OLD_RIGHT), count(&old, OLD_RIGHT));
    assert_eq!(changed, unchanged);
}

#[test]
fn the_last_member_for_a_group_wins() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = context();
    let mut renderer = two_groups(&context);
    let old = drawn(&mut renderer, &context);
    let whole = GroupDraw {
        indices: 0..6,
        winding: crate::object::Winding::Ordinary,
        ..half_draw()
    };
    update(
        &mut renderer,
        &[select(half_draw()), records(LEFT), select(whole)],
    );
    let new = drawn(&mut renderer, &context);
    assert_eq!(count(&new, NEW), count(&old, OLD_LEFT));
}

fn assert_next_generation_draws_the_update(published: bool) {
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = context();
    let mut previous = two_groups(&context);
    let old = drawn(&mut previous, &context);
    update(&mut previous, &[records(LEFT), select(half_draw())]);
    if published {
        frame(&mut previous, &context);
    }
    let mut next = shadowed(&context, &empty_scene(), settings()).unwrap();
    next.scene_mut()
        .retain_declared_route_from(previous.scene_mut())
        .unwrap();
    let new = drawn(&mut next, &context);
    assert!(count(&new, NEW) > 0);
    assert!(count(&new, NEW) < count(&old, OLD_LEFT));
}

#[test]
fn a_new_generation_draws_a_published_update() {
    assert_next_generation_draws_the_update(true);
}

#[test]
fn a_new_generation_draws_an_owed_update() {
    assert_next_generation_draws_the_update(false);
}

/// `refused` follows a valid member. Its error is exact and the next frame is unchanged.
fn assert_update_refused(
    refused: GameMaterialInputUpdate,
    expected: impl FnOnce(&GameProgramError) -> bool,
) {
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = context();
    let mut renderer = two_groups(&context);
    let old = drawn(&mut renderer, &context);
    let result = renderer
        .scene_mut()
        .update_game_material_inputs(0, &[records(LEFT), refused]);
    assert!(
        matches!(&result, Err(DrawError::GameProgram(error)) if expected(error)),
        "{result:?}"
    );
    assert_eq!(drawn(&mut renderer, &context), old);
}

#[test]
fn records_of_an_unknown_group_are_refused() {
    assert_update_refused(records(99), |error| {
        matches!(error, GameProgramError::UnknownGroup { group: 99 })
    });
}

#[test]
fn records_of_another_length_are_refused() {
    let short = GameMaterialInputUpdate::GroupRecords {
        group: RIGHT,
        bytes: vec![0; 31].into(),
    };
    assert_update_refused(short, |error| {
        matches!(
            error,
            GameProgramError::GroupRecordLength {
                group: RIGHT,
                expected: 32,
                actual: 31
            }
        )
    });
}

#[test]
fn a_selected_draw_with_a_missing_part_is_refused() {
    let draw = half_draw;
    assert_update_refused(
        select(GroupDraw {
            material: 90,
            ..draw()
        }),
        |error| {
            matches!(
                error,
                GameProgramError::GroupMaterial {
                    group: LEFT,
                    material: 90
                }
            )
        },
    );
    assert_update_refused(select(GroupDraw { mesh: 91, ..draw() }), |error| {
        matches!(
            error,
            GameProgramError::GroupMesh {
                group: LEFT,
                mesh: 91
            }
        )
    });
    assert_update_refused(
        select(GroupDraw {
            level: 92,
            ..draw()
        }),
        |error| {
            matches!(
                error,
                GameProgramError::GroupLevel {
                    group: LEFT,
                    mesh: 1,
                    level: 92
                }
            )
        },
    );
    assert_update_refused(
        select(GroupDraw {
            indices: 0..99,
            winding: crate::object::Winding::Ordinary,
            ..draw()
        }),
        |error| {
            matches!(
                error,
                GameProgramError::GroupIndices {
                    group: LEFT,
                    start: 0,
                    end: 99
                }
            )
        },
    );
}

#[test]
fn records_of_a_group_of_another_format_are_refused() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = context();
    let scene = super::super::declared_casters::declared_scene_with_engine_stream_placement();
    let mut programs = GameMaterialPrograms::default();
    programs.register(group_program());
    programs.register(super::super::declared_casters::game_program(1));
    let mut registered = group(LEFT, [0.8, 0.4, 0.2, 1.0], -0.55, bounds());
    registered.draw.mesh = 2;
    programs.register_group(registered).unwrap();
    let mut renderer = shadowed(&context, &scene, settings()).unwrap();
    renderer
        .scene_mut()
        .set_game_material_programs(&programs)
        .unwrap();
    renderer.scene_mut().set_deferred_route(Some(route()));
    let old = drawn(&mut renderer, &context);
    assert!(count(&old, OLD_LEFT) > 0);
    let result = renderer
        .scene_mut()
        .update_game_material_inputs(1, &[records(LEFT)]);
    assert!(
        matches!(
            &result,
            Err(DrawError::GameProgram(GameProgramError::GroupFormat {
                group: LEFT,
                registered: 0,
                format: 1
            }))
        ),
        "{result:?}"
    );
    assert_eq!(drawn(&mut renderer, &context), old);
}

#[test]
fn a_same_frame_capture_shows_an_owed_update() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = context();
    let mut renderer = two_groups(&context);
    let old = drawn(&mut renderer, &context);
    renderer
        .set_depth_fitting(
            &context,
            Some(SdsmSettings {
                policy: AdoptionPolicy::SameFrameCapture,
                range: super::super::sdsm::policy(),
            }),
        )
        .unwrap();
    update(&mut renderer, &[records(LEFT)]);
    let target = OffscreenTarget::new(context.device(), view().viewport()).unwrap();
    let attachments = lit_attachments(&target);
    lit_scheduler(&context)
        .encoding()
        .render_depth_fitted(
            &context,
            &view(),
            ColorDepth {
                color: &attachments.color,
                depth: &attachments.depth,
            },
            HostFrame {
                source_frame: Some(0),
                same_frame_capture: true,
                terms: &[],
            },
            &mut renderer,
        )
        .unwrap();
    let new = target_pixels(&mut renderer, &context);
    assert_eq!(count(&new, NEW), count(&old, OLD_LEFT));
    assert_eq!(count(&new, OLD_LEFT), 0);
}

#[test]
fn an_empty_group_takes_empty_records_and_uploads_nothing() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = context();
    let mut empty = group(LEFT, [0.8, 0.4, 0.2, 1.0], -0.55, bounds());
    empty.count = 0;
    empty.data = crate::object::GroupData::Records(Vec::new().into());
    let mut programs = GameMaterialPrograms::default();
    programs.register(group_program());
    programs.register_group(empty).unwrap();
    let mut renderer = shadowed(&context, &empty_scene(), settings()).unwrap();
    renderer
        .scene_mut()
        .set_game_material_programs(&programs)
        .unwrap();
    renderer.scene_mut().set_deferred_route(Some(route()));
    frame(&mut renderer, &context);
    let (old, unchanged) = measured(&mut renderer, &context);
    update(
        &mut renderer,
        &[GameMaterialInputUpdate::GroupRecords {
            group: LEFT,
            bytes: Vec::new().into(),
        }],
    );
    assert_eq!(measured(&mut renderer, &context), (old, unchanged));
}
