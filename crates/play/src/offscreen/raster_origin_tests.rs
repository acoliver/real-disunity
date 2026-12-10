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

fn assert_checked_draws(lines: &[String]) {
    let draws: Vec<_> = lines
        .iter()
        .filter(|line| line.contains("kind=draw"))
        .collect();
    assert_eq!(draws.len(), 4, "{lines:?}");
    for line in &draws {
        assert!(line.contains("geometry=indexed"), "{line}");
        assert!(line.contains("elements=0..6"), "{line}");
        assert!(line.contains("instances=0..1"), "{line}");
        assert!(line.contains("blend="), "{line}");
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
    assert!(attachments.iter().all(|line| line.contains("load=Load")
        && line.contains("store=Store")
        && line.contains("resolve=none")));
}

#[test]
fn attachment_effects_stay_separate_and_fullscreen_draw_state_is_unavailable() {
    let clear = super::attachment_detail(
        12,
        "offscreen list",
        0,
        1,
        worldrunner_render_post::AttachmentLoad::ClearColor(wgpu::Color::BLACK),
        wgpu::StoreOp::Store,
        true,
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

    let fullscreen = super::fullscreen_detail(12, "offscreen list", 0);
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
