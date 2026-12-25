use super::TerminalCapture;
use crate::PlayError;

/// Samples and receipt from one joined display staging callback, in suspect/control order.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DisplayCaptureEvidence {
    pub display_composite_srgb8: [[u8; 3]; 2],
    pub stages: DisplayStagesEvidence,
    pub points: [[u32; 2]; 2],
    pub display_composite_receipt: DisplayCompositeReceipt,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DisplayStagesEvidence {
    pub final_composite: [[u8; 3]; 2],
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DisplayCompositeReceipt {
    pub offer: DisplayOfferEvidence,
    pub submitted: DisplaySubmittedEvidence,
    pub delivered: DisplayDeliveredEvidence,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DisplayOfferEvidence {
    pub id: &'static str,
    pub state: DisplayOfferState,
    pub play_frame: u64,
    pub ticket: &'static str,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DisplayOfferState {
    Enqueued,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DisplaySubmittedEvidence {
    pub request_id: u64,
    pub generation: u64,
    pub viewer_frame: u64,
    pub play_frame: u64,
    pub ticket: &'static str,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DisplayDeliveredEvidence {
    pub request_id: u64,
    pub generation: u64,
    pub viewer_frame: u64,
    pub state: DisplayDeliveryState,
    pub extent: [u32; 2],
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DisplayDeliveryState {
    Completed,
}

pub(crate) struct DisplayJoin<'a> {
    pub id: u64,
    pub event_generation: u64,
    pub accepted_generation: u64,
    pub play_frame: u64,
    pub points: [[u32; 2]; 2],
    pub extent: [u32; 2],
    pub outcome: &'a worldrunner_scene_viewer::RetainedCaptureOutcome,
    pub terminal: &'a TerminalCapture,
}

pub(crate) fn join_display(join: &DisplayJoin<'_>) -> Result<DisplayCaptureEvidence, PlayError> {
    let (frame, extent, points, samples) = checked_display_identity(join)?;
    Ok(display_receipt(join, frame, extent, points, samples))
}

/// The frame, extent, sample points and sampled colours of a joined capture.
type DisplayIdentity = (u64, [u32; 2], [[u32; 2]; 2], [[u8; 3]; 2]);

fn checked_display_identity(join: &DisplayJoin<'_>) -> Result<DisplayIdentity, PlayError> {
    use worldrunner_scene_viewer::RetainedCaptureOutcome::Completed;

    let invalid = || PlayError::Invalid("display capture did not join its selected offer".into());
    let Completed {
        frame,
        observation,
        image,
        ..
    } = join.outcome
    else {
        return Err(invalid());
    };
    let diagnostic = observation
        .display_diagnostic
        .as_ref()
        .ok_or_else(invalid)?;
    if join.id != diagnostic.request_id()
        || join.event_generation != join.accepted_generation
        || join.event_generation != observation.generation
        || join.event_generation != diagnostic.generation()
        || *frame != diagnostic.frame()
        || image.viewport.width != join.extent[0]
        || image.viewport.height != join.extent[1]
        || join.terminal.frame != join.play_frame
    {
        return Err(invalid());
    }
    let signature = diagnostic.result().map_err(|_| invalid())?;
    if signature.extent != join.extent || signature.points != join.points {
        return Err(invalid());
    }
    if !diagnostic.matches_ticket(&join.terminal.ticket) {
        return Err(invalid());
    }
    Ok((
        *frame,
        signature.extent,
        signature.points,
        signature.samples,
    ))
}

fn display_receipt(
    join: &DisplayJoin<'_>,
    frame: u64,
    extent: [u32; 2],
    points: [[u32; 2]; 2],
    samples: [[u8; 3]; 2],
) -> DisplayCaptureEvidence {
    let ticket = "selected-play-offer";
    DisplayCaptureEvidence {
        display_composite_srgb8: samples,
        stages: DisplayStagesEvidence {
            final_composite: samples,
        },
        points,
        display_composite_receipt: DisplayCompositeReceipt {
            offer: DisplayOfferEvidence {
                id: "play-selected-display",
                state: DisplayOfferState::Enqueued,
                play_frame: join.play_frame,
                ticket,
            },
            submitted: DisplaySubmittedEvidence {
                request_id: join.id,
                generation: join.event_generation,
                viewer_frame: frame,
                play_frame: join.play_frame,
                ticket,
            },
            delivered: DisplayDeliveredEvidence {
                request_id: join.id,
                generation: join.event_generation,
                viewer_frame: frame,
                state: DisplayDeliveryState::Completed,
                extent,
            },
        },
    }
}
