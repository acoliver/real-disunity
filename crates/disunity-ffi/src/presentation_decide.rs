//! What a prepare against a base has to do: reuse the stored frame, rebuild only its UI, or
//! extract the whole frame.
use crate::{
    presentation::{DisunityPrepareFromBase, DisunityPresentation, UiPart},
    presentation_profile::DisunityPrepareProfile,
};

/// What a prepare against a base has to do.
pub(crate) enum Prepare {
    /// The base still describes the frame.
    Same(DisunityPresentation),
    /// Only UI changed since the base: replace the UI of the stored frame.
    UiOnly(UiPart),
    /// Extract the whole frame; `changed` when the base matched with changes since.
    Full { changed: bool },
}

/// What `decide` found: what to do, whether a script callback is in flight, and, while the
/// update is profiled, the feed rows behind the decision.
pub(crate) struct Decided {
    pub(crate) prepare: Prepare,
    pub(crate) in_flight: bool,
    pub(crate) profile: Option<DisunityPrepareProfile>,
}

pub(crate) fn decide(
    session: &crate::store::Session,
    world: u64,
    request: &DisunityPrepareFromBase,
) -> Decided {
    use worldrunner_world_simulation::{ChangeChannels, ChangeKind, FeedChanges};
    let in_flight = session
        .dispatch
        .tickets
        .values()
        .any(|ticket| session.native.callback_pending(*ticket));
    let profiled = crate::graphics_snapshot::profile_active();
    let full = |profile: Option<DisunityPrepareProfile>| Decided {
        prepare: Prepare::Full { changed: false },
        in_flight,
        profile,
    };
    let Some(stamp) = session.prepared_stamp.as_ref().filter(|stamp| {
        stamp.world == world
            && stamp.width == request.viewport_width
            && stamp.height == request.viewport_height
            && stamp.glyph_floor == request.glyph_floor
            && stamp.token == request.token
    }) else {
        return full(profiled.then(Default::default));
    };
    let FeedChanges::Changes { batch, .. } = session
        .native
        .feed_changes_since(stamp.cursor, ChangeChannels::ALL)
    else {
        return full(profiled.then(Default::default));
    };
    // Interpolated poses move with the clock without feed rows, so neither the stored frame
    // nor its world part can be reused while a body interpolates.
    let reusable = !in_flight
        && !stamp.mid_callback
        && stamp.unfed == session.native.unfed_presentation_inputs()
        && !session.native.presentation_interpolates();
    let prepare = if reusable && batch.is_empty() {
        Prepare::Same(stamp.header)
    } else if reusable && batch.iter().all(|change| change.kind == ChangeKind::Ui) {
        Prepare::UiOnly(stamp.ui_part)
    } else {
        Prepare::Full {
            changed: !batch.is_empty(),
        }
    };
    Decided {
        prepare,
        in_flight,
        profile: profiled.then(|| DisunityPrepareProfile::counting(&batch)),
    }
}
