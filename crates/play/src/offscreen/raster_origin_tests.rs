use super::{OriginContext, RasterSlot, report_lines};

#[test]
fn admitted_compacted_draw_reports_real_two_color_views_and_original_record() {
    let (lines, textures) =
        crate::offscreen::tests::draw_mesh::admitted_compacted_draw_projection();
    assert_views(&lines, &textures);
    assert_checked_draws(&lines);
    assert_attachments(&lines);
}

fn assert_views(lines: &[String], textures: &[worldrunner_render_program::ids::TextureId; 2]) {
    let views: Vec<_> = lines
        .iter()
        .filter(|line| line.contains("kind=color"))
        .collect();
    assert_eq!(views.len(), 2, "{lines:?}");
    for (slot, (line, texture)) in views.into_iter().zip(textures).enumerate() {
        assert!(line.contains("frame 41"), "{line}");
        assert!(line.contains("occurrence=0"), "{line}");
        assert!(line.contains("original-record=1"), "{line}");
        assert!(line.contains(&format!("slot={slot} kind=color")), "{line}");
        assert!(line.contains(&format!("texture=#{}", texture.0)), "{line}");
        assert!(line.contains("mips: 0..1"), "{line}");
        assert!(line.contains("layers: 0..1"), "{line}");
    }
}

/// The prefix every admitted raster detail row carries: the frame, stage, occurrence and the
/// fail-closed origin attribution, so a reader can join any row to its record without guessing
/// from stage and occurrence.
fn assert_origin_prefix(line: &str) {
    assert!(
        line.contains("frame 41 admitted raster stage=offscreen list occurrence=0 original-record=1 source-id-trust=known-stage+occurrence"),
        "{line}"
    );
}

fn assert_checked_draws(lines: &[String]) {
    let draws: Vec<_> = lines
        .iter()
        .filter(|line| line.contains("kind=draw"))
        .collect();
    assert_eq!(draws.len(), 4, "{lines:?}");
    for line in &draws {
        assert_origin_prefix(line);
        assert!(line.contains("geometry=indexed"), "{line}");
        assert!(line.contains("elements=0..6"), "{line}");
        assert!(line.contains("instances=0..1"), "{line}");
        assert!(line.contains("blend="), "{line}");
    }
    for (index, slot) in [(0, 0), (1, 0), (0, 1), (1, 1)] {
        let keyed = draws
            .iter()
            .find(|line| line.contains(&format!("kind=draw draw={index} slot={slot}")))
            .unwrap_or_else(|| panic!("no draw row for draw={index} slot={slot}: {draws:?}"));
        assert_origin_prefix(keyed);
    }
    assert_slot_zero(&draws);
    assert_slot_one(&draws);
}

fn assert_slot_zero(draws: &[&String]) {
    let slot: Vec<_> = draws
        .iter()
        .filter(|line| line.contains("slot=0"))
        .collect();
    assert_eq!(slot.len(), 2, "{draws:?}");
    assert!(
        slot.iter()
            .all(|line| line.contains("write-mask=ALPHA") && line.contains("write-eligible=true"))
    );
    assert_eq!(
        slot[0].replace("draw=0", "draw=N"),
        slot[1].replace("draw=1", "draw=N")
    );
}

fn assert_slot_one(draws: &[&String]) {
    let absent = draws
        .iter()
        .find(|line| line.contains("draw=0") && line.contains("slot=1"))
        .unwrap();
    assert!(
        absent.contains("write-mask=empty")
            && absent.contains("blend=disabled")
            && absent.contains("write-eligible=false"),
        "{absent}"
    );
    let present = draws
        .iter()
        .find(|line| line.contains("draw=1") && line.contains("slot=1"))
        .unwrap();
    assert!(present.contains("write-mask=ALPHA"), "{present}");
    assert!(present.contains("color: BlendComponent { src_factor: SrcAlpha, dst_factor: OneMinusSrcAlpha, operation: Add }"), "{present}");
    assert!(present.contains("alpha: BlendComponent { src_factor: SrcAlpha, dst_factor: OneMinusSrcAlpha, operation: Add }"), "{present}");
}

fn assert_attachments(lines: &[String]) {
    let attachments: Vec<_> = lines
        .iter()
        .filter(|line| line.contains("kind=attachment"))
        .collect();
    assert_eq!(attachments.len(), 2, "{lines:?}");
    for (slot, line) in attachments.iter().enumerate() {
        assert_origin_prefix(line);
        assert!(
            line.contains(&format!("kind=attachment slot={slot}")),
            "{line}"
        );
        assert!(
            line.contains("load=Load")
                && line.contains("store=Store")
                && line.contains("resolve=none")
        );
    }
}

/// The detail-row prefix the production code must build: the frame, stage, occurrence and the
/// fail-closed origin attribution every detail row must carry. Written independently of the
/// formatter so a wrong borrow of another record fails here.
fn detail_prefix(
    frame: u64,
    stage: &'static str,
    occurrence: u32,
    context: &OriginContext,
) -> String {
    let origin = super::original_record(
        worldrunner_render_post::StageId::new(stage, 0),
        occurrence,
        &context.ordinals,
    )
    .map_or_else(
        || "unknown (not proven)".to_owned(),
        |index| index.to_string(),
    );
    let trusted = super::original_record(
        worldrunner_render_post::StageId::new(stage, 0),
        occurrence,
        &context.ordinals,
    )
    .is_some();
    format!(
        "frame {frame} admitted raster stage={stage} occurrence={occurrence} original-record={origin} source-id-trust={}",
        if trusted {
            "known-stage+occurrence"
        } else {
            "untrusted"
        }
    )
}

#[test]
fn attachment_effects_stay_separate_and_fullscreen_draw_state_is_unavailable() {
    let context = OriginContext {
        frame: 12,
        ordinals: vec![4],
    };
    let clear = super::attachment_detail(
        &context,
        worldrunner_render_post::StageId::new("offscreen list", 0),
        0,
        1,
        worldrunner_render_post::AttachmentLoad::ClearColor(wgpu::Color::BLACK),
        wgpu::StoreOp::Store,
        true,
    );
    assert!(
        clear.starts_with(&detail_prefix(12, "offscreen list", 0, &context)),
        "{clear}"
    );
    assert!(clear.contains("kind=attachment slot=1"), "{clear}");
    assert!(
        clear.contains("load=ClearColor") && clear.contains("store=Store"),
        "{clear}"
    );
    assert!(clear.contains("resolve=present"), "{clear}");
    assert!(
        !clear.contains("write-mask"),
        "attachment effects are not draw eligibility"
    );

    let fullscreen = super::fullscreen_detail(
        &context,
        worldrunner_render_post::StageId::new("offscreen list", 0),
        0,
    );
    assert!(
        fullscreen.starts_with(&detail_prefix(12, "offscreen list", 0, &context)),
        "{fullscreen}"
    );
    assert!(fullscreen.contains("kind=fullscreen"), "{fullscreen}");
    assert!(fullscreen.contains("draw=unavailable"), "{fullscreen}");
    assert!(fullscreen.contains("geometry=unavailable"), "{fullscreen}");
    assert!(
        fullscreen.contains("write-mask=unavailable"),
        "{fullscreen}"
    );
    assert!(fullscreen.contains("blend=unavailable"), "{fullscreen}");
}

#[test]
fn untrusted_origin_rows_stay_untrusted_and_absent_targets_report_unavailable() {
    let context = OriginContext {
        frame: 12,
        ordinals: vec![],
    };
    let fullscreen = super::fullscreen_detail(
        &context,
        worldrunner_render_post::StageId::new("offscreen camera", 0),
        0,
    );
    assert!(
        fullscreen.contains("original-record=unknown (not proven) source-id-trust=untrusted"),
        "{fullscreen}"
    );

    // A checked target state that exists makes eligibility real: an empty mask with a nonempty
    // range is false, never unavailable, and the exact blend still prints.
    let draw = super::draw_detail(
        &context,
        worldrunner_render_post::StageId::new("offscreen camera", 0),
        0,
        0,
        0,
        (true, 0..6, 0..1),
        &Some((wgpu::ColorWrites::empty(), Some(wgpu::BlendState::REPLACE))),
    );
    assert!(
        draw.contains("write-eligible=false")
            && draw.contains("write-mask=empty")
            && draw.contains("blend=explicit BlendState {"),
        "{draw}"
    );
    // An absent target state leaves eligibility unresolved and says so on every field.
    let absent = super::draw_detail(
        &context,
        worldrunner_render_post::StageId::new("offscreen camera", 0),
        0,
        0,
        0,
        (true, 0..6, 0..1),
        &None,
    );
    assert!(
        absent.contains("write-eligible=unavailable")
            && absent.contains("write-mask=unavailable")
            && absent.contains("blend=unavailable"),
        "{absent}"
    );
    // The negative origin case: a nonzero stage level and an empty ordinal map leave the row
    // untrusted while the target state itself stays unavailable.
    let untrusted = super::row_prefix(
        12,
        worldrunner_render_post::StageId::new("offscreen camera", 1),
        0,
        &context,
    );
    assert_eq!(
        untrusted,
        "frame 12 admitted raster stage=offscreen camera occurrence=0 original-record=unknown (not proven) source-id-trust=untrusted",
        "{untrusted}"
    );
    // Keep the ranges and slot even when the geometry is empty and the state absent.
    let empty_range_absent = super::draw_detail(
        &context,
        worldrunner_render_post::StageId::new("offscreen camera", 0),
        0,
        1,
        1,
        (true, 0..0, 0..1),
        &None,
    );
    assert!(
        empty_range_absent.contains("kind=draw draw=1 slot=1 geometry=indexed elements=0..0 instances=0..1 write-eligible=unavailable write-mask=unavailable blend=unavailable"),
        "{empty_range_absent}"
    );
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
