//! Values sent through `update_game_material_inputs` belong to the registered groups. A frame
//! source draws with its own constants, and leaving it brings the sent values back.
use super::selected_constants::{
    BLACK, ConstantsSource, block, constants, constants_programs, constants_renderer, draw_halves,
    plain_group,
};
use super::uniform_groups::{GREEN, RED, YELLOW};
use super::*;
use crate::draw::DeclaredFrame;
use crate::object::GameMaterialInputUpdate;
use std::collections::BTreeSet;
use std::sync::Arc;

fn send(renderer: &mut ShadowedScene, blocks: &[(u32, [f32; 4])]) {
    let updates: Vec<_> = blocks
        .iter()
        .map(|&(index, value)| GameMaterialInputUpdate::FrameConstants {
            block: index,
            bytes: block(value),
        })
        .collect();
    renderer
        .scene_mut()
        .update_game_material_inputs(0, &updates)
        .unwrap();
}

/// A registered choice-0 group on the left, and a source that draws its own on the right with
/// green constants.
fn registered_and_sourced(context: &GpuContext) -> (ShadowedScene, Arc<ConstantsSource>) {
    let mut programs = constants_programs();
    programs.register_group(plain_group(311, 0, -0.45)).unwrap();
    let source = ConstantsSource::new(DeclaredFrame {
        groups: vec![plain_group(312, 0, 0.45)],
        constants: vec![constants(0, 0.0, 1.0)],
    });
    let renderer = constants_renderer(context, &programs, source.clone());
    (renderer, source)
}

fn left(colour: [u8; 4]) -> [BTreeSet<[u8; 4]>; 2] {
    [[colour].into(), [].into()]
}

fn right(colour: [u8; 4]) -> [BTreeSet<[u8; 4]>; 2] {
    [[].into(), [colour].into()]
}

const SCENE_RED: (u32, [f32; 4]) = (0, [1.0, 0.0, 0.0, 0.0]);
const FRAME_GREEN: (u32, [f32; 4]) = (1, [0.0, 1.0, 0.0, 0.0]);
const FRAME_NONE: (u32, [f32; 4]) = (1, [0.0; 4]);

#[test]
fn registered_groups_draw_with_the_values_sent_before_the_source() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = context();
    let (mut renderer, _source) = registered_and_sourced(&context);
    send(&mut renderer, &[SCENE_RED, FRAME_NONE]);
    assert_eq!(draw_halves(&mut renderer, &context), right(GREEN));
    renderer.scene_mut().set_deferred_route(Some(route()));
    assert_eq!(draw_halves(&mut renderer, &context), left(RED));
}

#[test]
fn an_update_sent_while_a_source_is_active_waits_for_the_registered_groups() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = context();
    let (mut renderer, _source) = registered_and_sourced(&context);
    send(&mut renderer, &[SCENE_RED, FRAME_NONE]);
    assert_eq!(draw_halves(&mut renderer, &context), right(GREEN));
    send(&mut renderer, &[SCENE_RED, FRAME_GREEN]);
    assert_eq!(
        draw_halves(&mut renderer, &context),
        right(GREEN),
        "the source still draws with its own constants"
    );
    renderer.scene_mut().set_deferred_route(Some(route()));
    assert_eq!(draw_halves(&mut renderer, &context), left(YELLOW));
}

#[test]
fn a_block_that_was_never_sent_returns_to_zeros() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = context();
    let (mut renderer, _source) = registered_and_sourced(&context);
    assert_eq!(draw_halves(&mut renderer, &context), right(GREEN));
    renderer.scene_mut().set_deferred_route(Some(route()));
    assert_eq!(draw_halves(&mut renderer, &context), left(BLACK));
}

#[test]
fn a_source_that_returns_draws_with_its_own_constants_again() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = context();
    let (mut renderer, source) = registered_and_sourced(&context);
    send(&mut renderer, &[SCENE_RED, FRAME_NONE]);
    assert_eq!(draw_halves(&mut renderer, &context), right(GREEN));
    renderer.scene_mut().set_deferred_route(Some(route()));
    assert_eq!(draw_halves(&mut renderer, &context), left(RED));
    renderer
        .scene_mut()
        .set_deferred_route(Some(route().with_group_source(source)));
    assert_eq!(draw_halves(&mut renderer, &context), right(GREEN));
}
