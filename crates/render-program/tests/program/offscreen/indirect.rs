//! A list item whose instance count is in a buffer: the planned draw reads draw args from that
//! buffer, and what is drawn is the count the buffer holds.

use worldrunner_render_post::contracts::{BufferUseKind, TypedWork};
use worldrunner_render_program::unity::offscreen::OffscreenError;
use worldrunner_render_program::unity::offscreen::frame::{
    IndirectArgs, Instances, ListDraw, OffscreenFrame,
};
use worldrunner_render_program::unity::runtime::BufferHandle;

use super::camera::{TARGET, fixture};
use super::lists::{item, list, whole};
use super::rig::{RED, Rig, ZERO, pixel};

/// Args for an indexed draw of the quad's six indices, `count` instances, at byte `offset` of a
/// buffer whose other words are junk the draw must not read.
fn args_buffer(rig: &mut Rig, count: u32, offset: u64) -> BufferHandle {
    let mut words = vec![0xDEAD_BEEF_u32; usize::try_from(offset / 4).unwrap()];
    words.extend([6, count, 0, 0, 0]);
    words.push(0xDEAD_BEEF);
    let bytes: Vec<u8> = words.into_iter().flat_map(u32::to_le_bytes).collect();
    rig.runtime.create_buffer("draw args", &bytes).unwrap()
}

fn indirect(buffer: BufferHandle, offset: u64) -> ListDraw {
    ListDraw {
        instances: Instances::Indirect(IndirectArgs { buffer, offset }),
        ..item(1, None)
    }
}

fn frame_of(rig: &mut Rig, draws: Vec<ListDraw>) -> OffscreenFrame {
    let mut frame = fixture(rig, 0);
    frame.records = vec![list(whole(TARGET), draws)];
    frame
}

#[test]
fn an_indirect_item_plans_a_draw_that_reads_its_args_as_indirect() {
    let mut rig = Rig::new();
    rig.runtime.set_indirect_draws_supported(true);
    let args = args_buffer(&mut rig, 1, 20);
    let frame = frame_of(&mut rig, vec![indirect(args, 20)]);
    let operations = rig.build(&frame).unwrap();
    let draws: Vec<_> = operations
        .operations()
        .iter()
        .filter(|operation| matches!(operation.work, TypedWork::Draws { .. }))
        .collect();
    let [operation] = draws.as_slice() else {
        panic!("one list, one draw operation");
    };
    let reads: Vec<_> = operation
        .buffers
        .iter()
        .filter(|usage| usage.kind == BufferUseKind::Indirect)
        .map(|usage| usage.view.range())
        .collect();
    assert_eq!(reads, vec![20..40]);
}

#[test]
fn the_draw_is_made_as_many_times_as_the_args_buffer_says() {
    // A fresh rig for each count: the list does not clear its target, so a shared one would
    // still hold the previous count's pixels.
    for (count, left) in [(1_u32, RED), (0, ZERO)] {
        let mut rig = Rig::new();
        rig.runtime.set_indirect_draws_supported(true);
        let args = args_buffer(&mut rig, count, 20);
        let frame = frame_of(&mut rig, vec![indirect(args, 20)]);
        let image = rig.run(&frame, &[(TARGET, 0, 0)]).unwrap().remove(0);
        assert_eq!(pixel(&image, 8, (1, 3)), left, "count {count}");
    }
}

#[test]
fn a_runtime_without_indirect_draws_refuses_the_item() {
    let mut rig = Rig::new();
    rig.runtime.set_indirect_draws_supported(false);
    let args = args_buffer(&mut rig, 1, 0);
    let frame = frame_of(&mut rig, vec![indirect(args, 0)]);
    assert!(matches!(
        rig.build(&frame).err(),
        Some(OffscreenError::Refused(_))
    ));
}
