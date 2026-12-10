use super::{OriginContext, RasterSlot, report_lines};

fn slot(
    occurrence: u32,
    colors: Vec<Option<(String, String)>>,
    resolves: Vec<Option<(String, String)>>,
) -> RasterSlot {
    RasterSlot {
        stage: "offscreen blit",
        variant: 0,
        occurrence,
        colors: colors
            .into_iter()
            .map(|view| view.map(|(a, s)| (a, s, None)))
            .collect(),
        resolves: resolves
            .into_iter()
            .map(|view| view.map(|(a, s)| (a, s, None)))
            .collect(),
    }
}

#[test]
fn admitted_projection_keeps_two_color_slots_and_original_record_after_compaction() {
    let context = OriginContext {
        frame: 41,
        ordinals: vec![1, 2],
    };
    let lines = report_lines(
        &context,
        [slot(
            0,
            vec![
                Some(("alloc-a".into(), "mip 0, layer 0".into())),
                Some(("alloc-b".into(), "mip 0, layer 0".into())),
            ],
            vec![None, None],
        )],
    );
    assert_eq!(lines.len(), 2);
    assert!(lines[0].contains("frame 41"));
    assert!(lines[0].contains("original-record=1"));
    assert!(lines[0].contains("slot=0 kind=color"));
    assert!(lines[0].contains("checked-allocation=alloc-a"));
    assert!(lines[1].contains("slot=1 kind=color"));
    assert!(lines[1].contains("checked-allocation=alloc-b"));
}

#[test]
fn admitted_projection_marks_unavailable_texture_and_distinguishes_resolve_subresource() {
    let context = OriginContext {
        frame: 9,
        ordinals: vec![3],
    };
    let lines = report_lines(
        &context,
        [RasterSlot {
            stage: "offscreen camera",
            variant: 0,
            occurrence: 0,
            colors: vec![None],
            resolves: vec![Some((
                "resolve-allocation".into(),
                "mip 1, layer 2".into(),
                None,
            ))],
        }],
    );
    assert_eq!(lines.len(), 2);
    assert!(lines[0].contains("frame 9"));
    assert!(lines[0].contains("original-record=3"));
    assert!(lines[0].contains("texture=unavailable"));
    assert!(lines[1].contains("kind=resolve"));
    assert!(lines[1].contains("checked-allocation=resolve-allocation"));
    assert!(lines[1].contains("mip 1, layer 2"));
}

#[test]
fn untrusted_stage_or_nonzero_variant_does_not_receive_original_record_identity() {
    let context = OriginContext {
        frame: 5,
        ordinals: vec![7],
    };
    for (stage, variant) in [("external route", 0), ("offscreen blit", 1)] {
        let lines = report_lines(
            &context,
            [RasterSlot {
                stage,
                variant,
                occurrence: 0,
                colors: vec![Some(("alloc".into(), "mip 0, layer 0".into(), None))],
                resolves: vec![None],
            }],
        );
        assert!(lines[0].contains("original-record=unknown (not proven)"));
        assert!(lines[0].contains("source-id-trust=untrusted"));
    }
}

#[test]
fn ordinary_report_has_no_selected_origin_without_target_reads() {
    let report = super::super::Report::default();
    assert!(report.raster_origin.is_none());
}
