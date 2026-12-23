use super::super::native_trace::actual_descriptor_shape_matches;
use super::super::{LiveAttachmentFeatures, LiveDrawFeatures, LiveDrawPass, RasterId};
use crate::StageId;

fn actual() -> LiveDrawPass {
    LiveDrawPass {
        raster_id: RasterId::new(StageId::new("CPU descriptor stand-in", 0), 0),
        actual_color_count: 1,
        actual_slot0_occupied: true,
        colors: vec![None],
        features: LiveDrawFeatures {
            has_depth: false,
            has_timestamps: false,
            has_occlusion_query: false,
            has_multiview: false,
        },
        attachments: LiveAttachmentFeatures {
            has_resolve: false,
            has_depth_slice: false,
        },
        binding_count: 0,
    }
}

#[test]
fn rejects_extra_actual_attachment_with_one_typed_slot() {
    let mut facts = actual();
    facts.actual_color_count = 2;
    facts.colors.push(None);
    assert!(!actual_descriptor_shape_matches(&facts));
}

#[test]
fn rejects_actual_empty_and_hole_at_slot_zero() {
    let mut empty = actual();
    empty.actual_color_count = 0;
    empty.actual_slot0_occupied = false;
    empty.colors.clear();
    assert!(!actual_descriptor_shape_matches(&empty));

    let mut hole = actual();
    hole.actual_slot0_occupied = false;
    hole.colors[0] = None;
    assert!(!actual_descriptor_shape_matches(&hole));
}

#[test]
fn rejects_every_unexpected_actual_descriptor_feature() {
    for mutate in [
        |facts: &mut LiveDrawPass| facts.attachments.has_resolve = true,
        |facts: &mut LiveDrawPass| facts.attachments.has_depth_slice = true,
        |facts: &mut LiveDrawPass| facts.features.has_depth = true,
        |facts: &mut LiveDrawPass| facts.features.has_timestamps = true,
        |facts: &mut LiveDrawPass| facts.features.has_occlusion_query = true,
        |facts: &mut LiveDrawPass| facts.features.has_multiview = true,
    ] {
        let mut facts = actual();
        mutate(&mut facts);
        assert!(!actual_descriptor_shape_matches(&facts));
    }
}
