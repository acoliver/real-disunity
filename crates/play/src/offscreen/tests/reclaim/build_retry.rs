//! A build the budget refuses after the frame's render textures were made room for gives back
//! what the snapshot does not name and builds again, once, before it leaves parts out.

use super::*;
use crate::offscreen::adapter::{Reclaiming, build_for};
use worldrunner_render_program::unity::offscreen::BuildKind;

impl Room {
    /// Maps the snapshot, makes room for its render textures as the host does and builds it,
    /// with the adapter to reclaim from when `reclaiming`, then waits for the GPU.
    fn build_frame(
        &mut self,
        snapshot: &GraphicsSnapshot,
        reclaiming: bool,
    ) -> (Result<(), OffscreenError>, Adapted) {
        let mut adapted = self.adapter.adapt(
            snapshot,
            &self.textures,
            &mut super::super::super::adapter::Gpu {
                state: &mut self.state,
                runtime: &mut self.runtime,
            },
            false,
            &std::collections::BTreeMap::new(),
            Settling::Wait,
        );
        let reclaimed = self.adapter.make_room(
            &mut self.state,
            &mut self.runtime,
            &adapted.frame,
            Settling::Wait,
        );
        adapted.report.reclaimed.add(reclaimed);
        let built = build_for(
            &mut self.state,
            &mut self.runtime,
            &self.device.2,
            &mut adapted,
            BuildKind::Ordinary,
            0,
            reclaiming.then_some(Reclaiming {
                adapter: &mut self.adapter,
                settling: Settling::Wait,
            }),
        )
        .map(drop);
        self.finish_gpu();
        (built, adapted)
    }
}

/// The largest budget below `live` that the arena's buffers accept, which are whole words.
fn just_under(live: u64) -> u64 {
    (live - 1) & !3
}

/// A room that holds the texture `C`, which the frame under test does not name, and a budget a
/// word short of what that frame takes when `C` stays: the textures it names fit and the render
/// texture is made room for, and the build then needs more than is left.
fn room_one_byte_short() -> Room {
    let mut whole = Room::new(64 << 20);
    whole.adapt(&naming(&[C], 4));
    whole.build_frame(&naming(&[A], 4), false).0.unwrap();
    let mut room = Room::new(just_under(whole.runtime.live_bytes()));
    let held = room.adapt(&naming(&[C], 4));
    assert_eq!(over_budget(&held), 0, "{:?}", held.causes);
    room
}

#[test]
fn a_build_the_budget_refuses_gives_back_an_unnamed_texture_and_builds_again() {
    let mut room = room_one_byte_short();
    let (built, adapted) = room.build_frame(&naming(&[A], 4), true);

    built.unwrap();
    let report = &adapted.report;
    assert_eq!(report.phases.refusals, 0, "{:?}", report.causes);
    assert_eq!(over_budget(report), 0, "{:?}", report.causes);
    assert_eq!(
        (report.reclaimed.textures, report.reclaimed.bytes),
        (1, TEXTURE_BYTES)
    );
    let held = |identity| {
        room.state
            .texture_handle(ids::stored_texture(identity).unwrap())
    };
    assert!(held(A).is_some(), "what the snapshot names stays");
    assert!(held(C).is_none(), "what it does not name was given back");
}

#[test]
fn without_the_retry_the_same_build_is_refused_over_budget() {
    let mut room = room_one_byte_short();
    let (built, adapted) = room.build_frame(&naming(&[A], 4), false);

    assert!(
        matches!(
            built,
            Err(OffscreenError::Program(ProgramError::OverBudget { .. }))
        ),
        "{built:?}"
    );
    assert_eq!(adapted.report.phases.refusals, 1);
    assert_eq!(adapted.report.reclaimed, Reclaimed::default());
}
