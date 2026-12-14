use super::*;
use crate::{
    DisplayCompositeReceipt, DisplayDeliveredEvidence, DisplayDeliveryState, DisplayOfferEvidence,
    DisplayOfferState, DisplayStagesEvidence, DisplaySubmittedEvidence,
};

fn display() -> DisplayCaptureEvidence {
    let samples = [[0, 0, 0], [5, 6, 7]];
    DisplayCaptureEvidence {
        points: [[2, 0], [1, 1]],
        display_composite_srgb8: samples,
        stages: DisplayStagesEvidence {
            final_composite: samples,
        },
        display_composite_receipt: DisplayCompositeReceipt {
            offer: DisplayOfferEvidence {
                id: "selected",
                state: DisplayOfferState::Enqueued,
                play_frame: 7,
                ticket: "original",
            },
            submitted: DisplaySubmittedEvidence {
                request_id: 3,
                generation: 8,
                viewer_frame: 12,
                play_frame: 7,
                ticket: "original",
            },
            delivered: DisplayDeliveredEvidence {
                request_id: 3,
                generation: 8,
                viewer_frame: 12,
                state: DisplayDeliveryState::Completed,
                extent: [3, 2],
            },
        },
    }
}

fn screen() -> TerminalRead {
    TerminalRead {
        frame: 7,
        complete: true,
        extent: [3, 2],
        format: wgpu::TextureFormat::Rgba8UnormSrgb,
    }
}

fn rows() -> Vec<u8> {
    (1..=24).collect()
}

#[test]
fn reads_bottom_first_screen_in_display_order_preserving_alpha_and_receipt() {
    let mut joined = display();
    for expected in [
        [[21, 22, 23, 24], [5, 6, 7, 8]],
        [[5, 6, 7, 8], [21, 22, 23, 24]],
    ] {
        let pair = screen().pair(joined.clone(), || Ok(rows())).unwrap();
        assert_eq!(pair.terminal_rgba8_srgb, expected);
        assert_eq!(pair.display, joined);
        joined.points.reverse();
        joined.display_composite_srgb8.reverse();
        joined.stages.final_composite.reverse();
    }
}

#[test]
fn refuses_wrong_frame_unfinished_ticket_and_wrong_image_before_mapping() {
    for bad in [
        TerminalRead {
            frame: 12,
            ..screen()
        },
        TerminalRead {
            complete: false,
            ..screen()
        },
        TerminalRead {
            extent: [2, 3],
            ..screen()
        },
        TerminalRead {
            format: wgpu::TextureFormat::Bgra8UnormSrgb,
            ..screen()
        },
        TerminalRead {
            format: wgpu::TextureFormat::Rgba16Float,
            ..screen()
        },
    ] {
        assert!(
            bad.pair(display(), || panic!("unexpected mapping"))
                .is_err()
        );
    }
}

#[test]
fn rejects_invalid_points_and_impossible_extents_before_mapping() {
    for (extent, points) in [
        ([3, 2], [[0, 0], [0, 0]]),
        ([3, 2], [[3, 0], [0, 0]]),
        ([3, 2], [[1, 1], [0, 2]]),
        ([0, 2], [[0, 0], [0, 1]]),
        ([3, 0], [[0, 0], [1, 0]]),
        ([u32::MAX; 2], [[0, 0], [1, 0]]),
    ] {
        let mut joined = display();
        joined.points = points;
        joined.display_composite_receipt.delivered.extent = extent;
        let terminal = TerminalRead { extent, ..screen() };
        assert!(
            terminal
                .pair(joined, || panic!("unexpected mapping"))
                .is_err()
        );
    }
}

#[test]
fn refuses_short_or_extra_rows_and_propagates_mapping_failure() {
    for len in [0, 23, 25, 32] {
        assert!(screen().pair(display(), || Ok(vec![0; len])).is_err());
    }
    let error = screen()
        .pair(display(), || Err(PlayError::Invalid("map failed".into())))
        .unwrap_err();
    assert_eq!(error.to_string(), "map failed");
}
