//! What a frame uploads for its constants and group blocks, and what a held, cancelled or
//! captured frame keeps.
use super::selected_constants::{
    BLACK, BLOCK, ConstantsSource, colours, constants, constants_programs, constants_renderer,
    draw_halves, drawn_halves, plain_group, two_choices,
};
use super::uniform_groups::{BLUE, GREEN, RED, YELLOW, group, registrations};
use super::*;
use crate::draw::DeclaredFrame;
use crate::object::{GroupData, InstanceGroup};
use std::sync::Arc;
use worldrunner_render_gpu::submission::capture::WriteKey;

/// Bytes of the whole uniform block of one group.
const GROUP_BLOCK: u64 = 32;

fn red_and_green() -> DeclaredFrame {
    two_choices(vec![constants(0, 1.0, 0.0), constants(1, 0.0, 1.0)])
}

/// The bytes one frame uploads through staging.
fn uploaded(renderer: &mut ShadowedScene, context: &GpuContext) -> u64 {
    let bytes = || context.submission().upload_staging().uploaded_bytes;
    let before = bytes();
    frame(renderer, context);
    bytes() - before
}

/// Prepares a frame, runs `change` while it is held, then submits or drops it.
fn held_frame(
    renderer: &mut ShadowedScene,
    context: &GpuContext,
    submit: bool,
    change: impl FnOnce(),
) {
    let target = OffscreenTarget::new(context.device(), view().viewport()).unwrap();
    let mut scheduler = crate::compositor::FrameRenderer::new(context.device());
    let color = target.color_attachment();
    let depth = target.depth_attachment();
    let prepared = context
        .submission()
        .prepare(context.device(), |encoder, _| {
            let attachments = crate::compositor::ColorDepth {
                color: &color,
                depth: &depth,
            };
            renderer.encode_with(context, &view(), attachments, encoder, &mut scheduler)
        })
        .map_err(worldrunner_render_gpu::submission::PrepareError::into_error)
        .unwrap();
    change();
    if submit {
        prepared.submit().unwrap().index().unwrap();
    } else {
        drop(prepared);
    }
}

#[test]
fn adjacent_choices_draw_with_their_own_constants_on_the_first_frame() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = context();
    let source = ConstantsSource::new(red_and_green());
    let mut renderer = constants_renderer(&context, &constants_programs(), source.clone());
    assert_eq!(draw_halves(&mut renderer, &context), colours(RED, GREEN));
    assert_eq!(source.selects(), 1);
}

#[test]
fn only_a_changed_block_uploads_and_equal_bytes_in_new_allocations_do_not() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = context();
    let source = ConstantsSource::new(red_and_green());
    let mut renderer = constants_renderer(&context, &constants_programs(), source.clone());
    for _ in 0..3 {
        frame(&mut renderer, &context);
    }
    let same_allocations = uploaded(&mut renderer, &context);
    source.frame.lock().constants = red_and_green().constants;
    assert_eq!(uploaded(&mut renderer, &context), same_allocations);

    // Only the scene block of choice 1 changes.
    source.frame.lock().constants[1] = constants(1, 1.0, 1.0);
    assert_eq!(
        uploaded(&mut renderer, &context),
        same_allocations + u64::from(BLOCK)
    );
    assert_eq!(drawn_halves(&mut renderer, &context), colours(RED, YELLOW));
    assert_eq!(uploaded(&mut renderer, &context), same_allocations);
    assert_eq!(drawn_halves(&mut renderer, &context), colours(RED, YELLOW));
}

#[test]
fn a_cancelled_frame_still_owes_its_changed_constants() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = context();
    let source = ConstantsSource::new(red_and_green());
    let mut renderer = constants_renderer(&context, &constants_programs(), source.clone());
    for _ in 0..3 {
        frame(&mut renderer, &context);
    }
    let unchanged = uploaded(&mut renderer, &context);
    source.frame.lock().constants[1] = constants(1, 1.0, 1.0);
    held_frame(&mut renderer, &context, false, || {});
    assert_eq!(drawn_halves(&mut renderer, &context), colours(RED, GREEN));
    assert_eq!(
        uploaded(&mut renderer, &context),
        unchanged + u64::from(BLOCK)
    );
    assert_eq!(drawn_halves(&mut renderer, &context), colours(RED, YELLOW));
}

#[test]
fn a_held_frame_draws_the_constants_and_blocks_it_was_prepared_with() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = context();
    let source = ConstantsSource::new(red_and_green());
    let mut renderer = constants_renderer(&context, &constants_programs(), source.clone());
    held_frame(&mut renderer, &context, true, || {
        source.set(DeclaredFrame {
            groups: vec![
                group(301, 0, -0.45, [0.0, 0.0, 1.0, 1.0]),
                plain_group(302, 1, 0.45),
            ],
            constants: vec![constants(0, 0.0, 0.0), constants(1, 1.0, 1.0)],
        });
    });
    assert_eq!(drawn_halves(&mut renderer, &context), colours(RED, GREEN));
    assert_eq!(draw_halves(&mut renderer, &context), colours(BLUE, YELLOW));
}

#[test]
fn newly_installed_programs_receive_constants_that_did_not_change() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = context();
    let source = ConstantsSource::new(red_and_green());
    let mut renderer = constants_renderer(&context, &constants_programs(), source);
    assert_eq!(draw_halves(&mut renderer, &context), colours(RED, GREEN));
    renderer
        .scene_mut()
        .set_game_material_programs(&constants_programs())
        .unwrap();
    assert_eq!(draw_halves(&mut renderer, &context), colours(RED, GREEN));
}

fn resident_keys(renderer: &mut ShadowedScene, context: &GpuContext) -> Vec<WriteKey> {
    renderer
        .scene_mut()
        .capture_write_keys(context.device())
        .unwrap()
        .into_iter()
        .filter(|key| matches!(key, WriteKey::Resident(_)))
        .collect()
}

#[test]
fn constants_have_capture_keys_before_the_first_selection() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = context();
    let source = ConstantsSource::new(red_and_green());
    let mut without = constants_renderer(&context, &registrations(), source.clone());
    let mut with = constants_renderer(&context, &constants_programs(), source.clone());
    let before = resident_keys(&mut with, &context);
    assert_eq!(source.selects(), 0);
    assert!(
        before.len() > resident_keys(&mut without, &context).len(),
        "the installed constant buffers add keys"
    );
    frame(&mut with, &context);
    let after = resident_keys(&mut with, &context);
    assert!(
        before.iter().all(|key| after.contains(key)),
        "a frame does not replace the keys"
    );
}

/// Two groups with new ids in every frame. The left one is blue in even frames, the right one in
/// odd frames.
fn changing_groups(index: u64) -> [InstanceGroup; 2] {
    let blue = |on: bool| [0.0, 0.0, if on { 1.0 } else { 0.0 }, 1.0];
    [
        group(400 + index * 2, 0, -0.45, blue(index.is_multiple_of(2))),
        group(401 + index * 2, 0, 0.45, blue(index % 2 == 1)),
    ]
}

fn black_constants(groups: Vec<InstanceGroup>) -> DeclaredFrame {
    DeclaredFrame {
        groups,
        constants: vec![constants(0, 0.0, 0.0)],
    }
}

/// Draws `frames` frames of changing groups and returns the distinct buffers seen after each.
fn draw_changing_groups(
    renderer: &mut ShadowedScene,
    context: &GpuContext,
    source: &ConstantsSource,
    frames: std::ops::Range<u64>,
) -> (Vec<wgpu::Buffer>, Vec<usize>) {
    let mut buffers: Vec<wgpu::Buffer> = Vec::new();
    let mut counts = Vec::new();
    for index in frames {
        let groups = changing_groups(index);
        let ids = [groups[0].id, groups[1].id];
        source.set(black_constants(groups.to_vec()));
        let expected = if index.is_multiple_of(2) {
            colours(BLUE, BLACK)
        } else {
            colours(BLACK, BLUE)
        };
        assert_eq!(draw_halves(renderer, context), expected, "frame {index}");
        let live = ids.map(|id| {
            renderer
                .scene_mut()
                .declared_group_buffer_for_test(id)
                .expect("a drawn group has a buffer")
        });
        assert_ne!(live[0], live[1], "live groups never share a buffer");
        for buffer in live {
            if !buffers.contains(&buffer) {
                buffers.push(buffer);
            }
        }
        counts.push(buffers.len());
    }
    (buffers, counts)
}

#[test]
fn idle_group_buffers_are_reused_and_live_ones_are_never_shared() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = context();
    let source = ConstantsSource::new(black_constants(Vec::new()));
    let mut renderer = constants_renderer(&context, &constants_programs(), source.clone());
    let (_, counts) = draw_changing_groups(&mut renderer, &context, &source, 0..16);
    assert_eq!(counts[7], counts[15], "the buffer count stops growing");
}

#[test]
fn a_shorter_prefix_in_a_reused_buffer_clears_the_old_tail() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = context();
    let source = ConstantsSource::new(black_constants(Vec::new()));
    let mut renderer = constants_renderer(&context, &constants_programs(), source.clone());
    let (buffers, _) = draw_changing_groups(&mut renderer, &context, &source, 0..8);
    // Offsets only: the colour, which the earlier frames wrote as blue, is the tail.
    let short = |id, offset: f32| {
        let mut short = plain_group(id, 0, offset);
        let GroupData::Uniform { prefix, .. } = &mut short.data else {
            unreachable!("plain groups are uniform groups");
        };
        *prefix = Arc::from(&prefix[..8]);
        short
    };
    for index in 0..4 {
        let ids = [500 + index * 2, 501 + index * 2];
        source.set(black_constants(vec![
            short(ids[0], -0.45),
            short(ids[1], 0.45),
        ]));
        assert_eq!(draw_halves(&mut renderer, &context), colours(BLACK, BLACK));
        for id in ids {
            let buffer = renderer.scene_mut().declared_group_buffer_for_test(id);
            assert!(
                buffers.contains(&buffer.expect("a drawn group has a buffer")),
                "group {id} takes an idle buffer"
            );
        }
    }
}

#[test]
fn a_cancelled_frame_still_owes_the_block_of_a_reused_buffer() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = context();
    let source = ConstantsSource::new(black_constants(Vec::new()));
    let mut renderer = constants_renderer(&context, &constants_programs(), source.clone());
    draw_changing_groups(&mut renderer, &context, &source, 0..8);
    source.set(black_constants(changing_groups(8).to_vec()));
    held_frame(&mut renderer, &context, false, || {});
    assert_eq!(drawn_halves(&mut renderer, &context), colours(BLACK, BLUE));
    assert_eq!(draw_halves(&mut renderer, &context), colours(BLUE, BLACK));
}

#[test]
fn an_unchanged_frame_uploads_and_allocates_nothing_for_its_groups() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = context();
    let source = ConstantsSource::new(black_constants(Vec::new()));
    let mut renderer = constants_renderer(&context, &constants_programs(), source.clone());
    draw_changing_groups(&mut renderer, &context, &source, 0..8);
    // Each readback waits for the GPU, so the next frame reuses the staging of the last one.
    let unchanged = uploaded(&mut renderer, &context);
    let drawn = drawn_halves(&mut renderer, &context);
    let census = context.submission().census().snapshot().total();
    assert_eq!(uploaded(&mut renderer, &context), unchanged);
    assert_eq!(drawn_halves(&mut renderer, &context), drawn);

    // One changed group takes an idle buffer and uploads its whole block.
    source.frame.lock().groups[0] = group(600, 0, -0.45, [0.0, 0.0, 1.0, 1.0]);
    assert_eq!(uploaded(&mut renderer, &context), unchanged + GROUP_BLOCK);
    assert_eq!(drawn_halves(&mut renderer, &context), colours(BLUE, BLUE));
    assert_eq!(context.submission().census().snapshot().total(), census);
}
