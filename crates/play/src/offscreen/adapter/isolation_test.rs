use std::sync::Arc;

use worldrunner_render_program::ids::{MeshId, RendererId, TextureId};
use worldrunner_render_program::layers::PropertyLayer;
use worldrunner_render_program::unity::offscreen::frame::Renderer;

use super::super::super::Report;
use super::super::super::frame::Adapted;
use super::{OffscreenFrame, Record, RetryContext, probe_records};
use worldrunner_render_program::unity::offscreen::{BuildKind, BuildOffer};

#[test]
fn per_record_isolation_does_not_clone_the_renderer_table() {
    const COUNT: usize = 2000;
    let mut frame = OffscreenFrame {
        renderers: (1..=COUNT as u64)
            .map(|id| {
                (
                    RendererId(id),
                    Renderer {
                        revision: 0,
                        mesh: MeshId(id),
                        materials: Arc::default(),
                        layer: 0,
                        block: Arc::default(),
                        slot_blocks: Arc::default(),
                        per_draw: std::sync::Arc::new(PropertyLayer::default()),
                    },
                )
            })
            .collect(),
        records: (1..=COUNT as u64)
            .map(|id| Record::Blit {
                source: TextureId(id),
                target: TextureId(id + 1),
                material: None,
                pass: 0,
            })
            .collect(),
        ..OffscreenFrame::default()
    };
    Renderer::take_clone_count();
    let mut probed = 0usize;
    probe_records(&mut frame, None, |part, _| {
        assert_eq!(part.records.len(), 1);
        probed += 1;
        probed.is_multiple_of(2)
    });
    let clones = Renderer::take_clone_count();
    assert_eq!(probed, COUNT);
    assert_eq!(frame.records.len(), COUNT / 2);
    assert!(
        clones <= COUNT,
        "{clones} renderer clones for {probed} probes"
    );
    println!("{clones} renderer clones for {probed} probes");
}

#[test]
fn probe_compaction_keeps_original_record_ordinals_aligned() {
    let record = |id| Record::Blit {
        source: TextureId(id),
        target: TextureId(id + 1),
        material: None,
        pass: 0,
    };
    let mut frame = OffscreenFrame {
        records: vec![record(1), record(2), record(3)],
        ..OffscreenFrame::default()
    };
    let mut ordinals = vec![0, 1, 2];
    probe_records(&mut frame, Some(&mut ordinals), |_, record| {
        !matches!(
            record,
            Record::Blit {
                source: TextureId(1),
                ..
            }
        )
    });
    assert_eq!(ordinals, [1, 2]);
    assert_eq!(frame.records.len(), ordinals.len());
}

fn adapted_records(count: usize) -> Adapted {
    let records = (1..=count as u64)
        .map(|id| Record::Blit {
            source: TextureId(id),
            target: TextureId(id + 1),
            material: None,
            pass: 0,
        })
        .collect();
    Adapted {
        frame: OffscreenFrame {
            records,
            ..OffscreenFrame::default()
        },
        report: Report::default(),
        placements: Vec::new(),
        authored_producer: None,
        record_ordinals: None,
        ui_error: None,
    }
}

fn retry_slots_after_pruning(
    original_len: usize,
    keep: impl Fn(&Record) -> bool,
) -> (usize, Vec<usize>) {
    let mut adapted = adapted_records(original_len);
    let retry = RetryContext::start(
        &mut adapted,
        BuildOffer {
            kind: BuildKind::Sync,
            retain_selections: true,
            ..BuildOffer::default()
        },
        None,
    );
    probe_records(
        &mut adapted.frame,
        adapted.record_ordinals.as_mut(),
        |_, record| keep(record),
    );
    let slots = retry.offer_for(&adapted).record_slots.unwrap();
    (slots.original_len, slots.ordinals.to_vec())
}

#[test]
fn trailing_pruned_record_keeps_original_len() {
    assert_eq!(
        retry_slots_after_pruning(3, |record| {
            !matches!(
                record,
                Record::Blit {
                    source: TextureId(3),
                    ..
                }
            )
        }),
        (3, vec![0, 1])
    );
}

#[test]
fn several_trailing_pruned_records_keep_original_len() {
    assert_eq!(
        retry_slots_after_pruning(4, |record| {
            !matches!(
                record,
                Record::Blit {
                    source: TextureId(2..=4),
                    ..
                }
            )
        }),
        (4, vec![0])
    );
}

#[test]
fn no_survivors_keep_original_len() {
    let (original_len, ordinals) = retry_slots_after_pruning(3, |_| false);
    assert_eq!(original_len, 3);
    assert!(ordinals.is_empty());
}

#[test]
fn ordinary_reclaim_retry_has_no_record_mapping() {
    let mut adapted = adapted_records(3);
    let retry = RetryContext::start(&mut adapted, BuildOffer::default(), None);
    assert!(retry.offer_for(&adapted).record_slots.is_none());
}
