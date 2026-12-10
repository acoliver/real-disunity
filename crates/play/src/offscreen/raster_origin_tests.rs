use super::{OriginContext, RasterSlot, report_lines};

#[test]
fn admitted_compacted_draw_reports_real_two_color_views_and_original_record() {
    let (lines, textures) =
        crate::offscreen::tests::draw_mesh::admitted_compacted_draw_projection();
    assert_eq!(lines.len(), 2, "{lines:?}");
    for (slot, texture) in textures.into_iter().enumerate() {
        let line = &lines[slot];
        assert!(line.contains("frame 41"), "{line}");
        assert!(line.contains("occurrence=0"), "{line}");
        assert!(line.contains("original-record=1"), "{line}");
        assert!(line.contains(&format!("slot={slot} kind=color")), "{line}");
        assert!(line.contains(&format!("texture=#{}", texture.0)), "{line}");
        assert!(line.contains("mips: 0..1"), "{line}");
        assert!(line.contains("layers: 0..1"), "{line}");
    }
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
    for (stage, variant, occurrence) in [
        ("external route", 0, 0),
        ("offscreen blit", 1, 0),
        ("offscreen blit", 0, 1),
    ] {
        let lines = report_lines(
            &context,
            [RasterSlot {
                stage,
                variant,
                occurrence,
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
