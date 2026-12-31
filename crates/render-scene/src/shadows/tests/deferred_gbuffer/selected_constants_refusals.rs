//! A refused constants list names its fault and leaves the last accepted frame in use.
use super::selected_constants::{
    BLACK, ConstantsSource, block, colours, constants, constants_program, constants_programs,
    constants_renderer, draw_halves, plain_group, two_choices,
};
use super::uniform_groups::{GREEN, RED, YELLOW};
use super::*;
use crate::draw::{DeclaredChoiceConstants, DeclaredFrame};
use crate::object::game_material::FrameConstantBlock;
use std::sync::Arc;

fn refused(renderer: &mut ShadowedScene, context: &GpuContext) -> String {
    let target = OffscreenTarget::new(context.device(), view().viewport()).unwrap();
    let mut scheduler = crate::compositor::FrameRenderer::new(context.device());
    render_target(renderer, &mut scheduler, context, &view(), &target)
        .expect_err("the constants list is refused")
        .to_string()
}

fn good() -> DeclaredFrame {
    two_choices(vec![constants(0, 1.0, 0.0), constants(1, 0.0, 1.0)])
}

/// Draws a good frame, then a frame with other groups, a changed first pair and `rest`, which is
/// refused. The good frame's list and constants must still be in use.
fn assert_refused(rest: Vec<DeclaredChoiceConstants>, names: &[&str]) {
    let context = context();
    let source = ConstantsSource::new(good());
    let mut renderer = constants_renderer(&context, &constants_programs(), source.clone());
    assert_eq!(draw_halves(&mut renderer, &context), colours(RED, GREEN));
    let bytes = || context.submission().upload_staging().uploaded_bytes;
    for _ in 0..2 {
        assert_eq!(draw_halves(&mut renderer, &context), colours(RED, GREEN));
    }
    let before = bytes();
    assert_eq!(draw_halves(&mut renderer, &context), colours(RED, GREEN));
    let unchanged = bytes() - before;
    let list = renderer.scene_mut().declared_group_list_for_test();
    let selected = renderer.scene_mut().selected_declared_frame().unwrap();

    let mut pairs = vec![constants(0, 1.0, 1.0)];
    pairs.extend(rest);
    source.set(DeclaredFrame {
        groups: vec![plain_group(303, 1, -0.45), plain_group(304, 0, 0.45)],
        constants: pairs,
    });
    let error = refused(&mut renderer, &context);
    for name in names {
        assert!(error.contains(name), "{name} is missing from: {error}");
    }
    let scene = renderer.scene_mut();
    assert!(Arc::ptr_eq(&list, &scene.declared_group_list_for_test()));
    assert!(Arc::ptr_eq(
        &selected,
        &scene.selected_declared_frame().unwrap()
    ));

    assert_eq!(
        super::selected_constants::drawn_halves(&mut renderer, &context),
        colours(RED, GREEN)
    );
    source.set(good());
    let before = bytes();
    assert_eq!(draw_halves(&mut renderer, &context), colours(RED, GREEN));
    assert_eq!(
        bytes() - before,
        unchanged,
        "recovery repaired a partial write"
    );
}

#[test]
fn a_duplicate_constants_key_is_refused_after_a_valid_first_pair() {
    let _session = crate::test_support::SceneTestSession::acquire();
    assert_refused(
        vec![constants(1, 0.0, 1.0), constants(1, 1.0, 0.0)],
        &["format 0", "choice 1", "twice"],
    );
}

#[test]
fn constants_for_an_unregistered_choice_are_refused() {
    let _session = crate::test_support::SceneTestSession::acquire();
    assert_refused(
        vec![constants(1, 0.0, 1.0), constants(7, 0.0, 1.0)],
        &["format 0", "choice 7"],
    );
}

#[test]
fn a_selected_choice_without_its_declared_blocks_is_refused() {
    let _session = crate::test_support::SceneTestSession::acquire();
    assert_refused(Vec::new(), &["format 0", "choice 1", "block 0"]);
    let mut no_frame = constants(1, 0.0, 1.0);
    no_frame.frame = Arc::from([]);
    assert_refused(vec![no_frame], &["format 0", "choice 1", "block 1"]);
}

#[test]
fn a_block_of_the_wrong_size_is_refused() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let mut short = constants(1, 0.0, 1.0);
    short.frame = Arc::from([0_u8; 12]);
    assert_refused(
        vec![short],
        &["format 0", "choice 1", "block 1", "12", "16"],
    );
}

/// Both choices are registered, but only choice 0 has a group.
fn one_visible(second: Option<DeclaredChoiceConstants>) -> DeclaredFrame {
    let mut pairs = vec![constants(0, 1.0, 0.0)];
    pairs.extend(second);
    DeclaredFrame {
        groups: vec![plain_group(305, 0, -0.45)],
        constants: pairs,
    }
}

#[test]
fn constants_of_a_registered_choice_without_a_group_are_checked_but_not_required() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = context();
    let source = ConstantsSource::new(one_visible(None));
    let mut renderer = constants_renderer(&context, &constants_programs(), source.clone());
    let left_red: [std::collections::BTreeSet<[u8; 4]>; 2] = [[RED].into(), [].into()];
    assert_eq!(draw_halves(&mut renderer, &context), left_red);
    source.set(one_visible(Some(constants(1, 0.0, 1.0))));
    assert_eq!(draw_halves(&mut renderer, &context), left_red);

    let mut short = constants(1, 0.0, 1.0);
    short.scene = Arc::from([0_u8; 12]);
    source.set(one_visible(Some(short)));
    let error = refused(&mut renderer, &context);
    for name in ["format 0", "choice 1", "block 0"] {
        assert!(error.contains(name), "{name} is missing from: {error}");
    }

    // The choice becomes visible later and draws with the constants of that frame.
    source.set(two_choices(vec![
        constants(0, 1.0, 0.0),
        constants(1, 1.0, 1.0),
    ]));
    assert_eq!(draw_halves(&mut renderer, &context), colours(RED, YELLOW));
}

#[test]
fn a_block_the_program_does_not_declare_must_be_empty() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = context();
    // Choice 1 is the plain uniform-group program, which declares no constant block. It draws the
    // green channel of the group's colour as red, so a black group stays black.
    let mut programs = crate::object::GameMaterialPrograms::default();
    programs.register(constants_program(0));
    programs.register(super::uniform_groups::program(1));
    let empty = DeclaredChoiceConstants {
        format: 0,
        choice: 1,
        scene: Arc::from([]),
        frame: Arc::from([]),
    };
    let source = ConstantsSource::new(two_choices(vec![constants(0, 1.0, 0.0), empty.clone()]));
    let mut renderer = constants_renderer(&context, &programs, source.clone());
    assert_eq!(draw_halves(&mut renderer, &context), colours(RED, BLACK));
    source.set(two_choices(vec![constants(0, 1.0, 0.0)]));
    assert_eq!(draw_halves(&mut renderer, &context), colours(RED, BLACK));

    let mut filled = empty;
    filled.frame = block([0.0; 4]);
    source.set(two_choices(vec![constants(0, 1.0, 0.0), filled]));
    let error = refused(&mut renderer, &context);
    for name in ["format 0", "choice 1", "block 1"] {
        assert!(error.contains(name), "{name} is missing from: {error}");
    }
}

#[test]
fn a_block_size_that_cannot_be_copied_is_refused_by_name() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = context();
    let mut program = constants_program(0);
    program.frame_constants[1] = FrameConstantBlock {
        index: 1,
        bytes: 18,
    };
    let mut programs = crate::object::GameMaterialPrograms::default();
    programs.register(program);
    let mut odd = constants(0, 1.0, 0.0);
    odd.frame = Arc::from([0_u8; 18]);
    let source = ConstantsSource::new(DeclaredFrame {
        groups: vec![plain_group(306, 0, 0.0)],
        constants: vec![odd],
    });
    let mut renderer = constants_renderer(&context, &programs, source);
    let error = refused(&mut renderer, &context);
    for name in ["format 0", "choice 0", "block 1", "multiple of 4"] {
        assert!(error.contains(name), "{name} is missing from: {error}");
    }
}
