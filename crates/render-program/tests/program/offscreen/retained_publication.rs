use std::ops::Range;
use std::sync::Arc;

use worldrunner_render_post::contracts::TypedWork;
use worldrunner_render_program::ids::{RendererId, TextureId};
use worldrunner_render_program::layers::PropertyLayer;
use worldrunner_render_program::properties::PropertyValue;
use worldrunner_render_program::unity::offscreen::OffscreenError;
use worldrunner_render_program::unity::offscreen::frame::{Instances, OffscreenFrame};

use super::{OTHER, Rig, TARGET, alpha, item, list, lists_frame, noop, upload_bytes};

const UNKNOWN_RENDERER: u64 = 999;

fn assert_later_refusal(rig: &mut Rig, frame: &OffscreenFrame) {
    let Err(refusal) = rig.state.build(&mut rig.runtime, &rig.arena, frame) else {
        panic!("the unknown renderer should refuse the frame");
    };
    assert_eq!(refusal.record, Some(2));
    let OffscreenError::Unknown(name) = refusal.error else {
        panic!("expected an unknown renderer refusal, got {refusal:?}");
    };
    assert_eq!(name, format!("renderer {:?}", RendererId(UNKNOWN_RENDERER)));
}

#[test]
fn a_refused_frame_does_not_publish_any_of_its_draw_lists() {
    let mut rig = noop();
    let mut frame = lists_frame(&mut rig);
    let with_view = |target, renderer, red| {
        let mut values = PropertyLayer::default();
        values
            .values
            .set("_Tint", PropertyValue::Vector([red, 0.0, 0.0, 1.0]));
        let view = Arc::new(values);
        (
            list(target, &view, vec![item(renderer, alpha())]),
            Arc::downgrade(&view),
        )
    };

    let (first, a_first) = with_view(TARGET, 1, 0.125);
    let (second, a_second) = with_view(OTHER, 3, 0.25);
    let published = [a_first, a_second];
    frame.records = vec![first, second];
    drop(rig.build(&frame).unwrap());
    frame.records.clear();
    for view in &published {
        assert!(
            view.upgrade().is_some(),
            "warm list did not retain its view"
        );
    }

    let (first, b_first) = with_view(TARGET, 1, 0.5);
    let (second, b_second) = with_view(OTHER, 3, 0.75);
    let (invalid, b_invalid) = with_view(TARGET, UNKNOWN_RENDERER, 1.0);
    frame.records = vec![second, first, invalid];
    assert_later_refusal(&mut rig, &frame);

    // Inspect ownership before another build can replace the retained lists.
    frame.records.clear();
    for view in &published {
        assert!(view.upgrade().is_some(), "lost a published view");
    }
    for view in [&b_first, &b_second, &b_invalid] {
        assert!(view.upgrade().is_none(), "kept a refused view");
    }

    let (second, next_second) = with_view(OTHER, 3, 0.75);
    let (first, next_first) = with_view(TARGET, 1, 0.5);
    frame.records = vec![second, first];
    drop(rig.build(&frame).unwrap());
    frame.records.clear();
    // Superseded lists are freed on the retirement thread while the rig is still live.
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    for (old, new) in published.into_iter().zip([next_first, next_second]) {
        while old.upgrade().is_some() && std::time::Instant::now() < deadline {
            std::thread::yield_now();
        }
        assert!(old.upgrade().is_none(), "kept a superseded view");
        assert!(new.upgrade().is_some(), "lost a replacement view");
    }
}

fn order_frame(rig: &mut Rig, second_target: TextureId) -> OffscreenFrame {
    let mut frame = lists_frame(rig);
    // Width identifies the actual color attachment across independent devices.
    for texture in &mut frame.render_textures {
        if texture.id == OTHER {
            texture.size = [12, 8];
        }
    }
    let view = Arc::new(PropertyLayer::default());
    let mut second = item(3, alpha());
    second.instances = Instances::Count(2);
    frame.records = vec![
        list(TARGET, &view, vec![item(1, alpha())]),
        list(second_target, &view, vec![second]),
    ];
    frame
}

#[derive(Debug, PartialEq, Eq)]
struct DrawCall {
    target_width: u32,
    indexed: bool,
    elements: Range<u32>,
    instances: Range<u32>,
    buffers: Vec<Range<u64>>,
}

#[derive(Debug, PartialEq, Eq)]
struct Assembly {
    calls: Vec<DrawCall>,
    uploads: Vec<Vec<u8>>,
}

fn assemble(rig: &mut Rig, frame: &OffscreenFrame) -> Assembly {
    let operations = rig.build(frame).unwrap();
    let calls = operations
        .operations()
        .iter()
        .filter_map(|op| {
            let TypedWork::Draws { pass, draws } = &op.work else {
                return None;
            };
            let color = pass.colors[0].as_ref().unwrap();
            let [draw] = draws.as_slice() else {
                panic!("expected one draw per list");
            };
            let (indexed, elements, instances) = draw.geometry_ranges();
            Some(DrawCall {
                target_width: color.view.view().texture().width(),
                indexed,
                elements,
                instances,
                buffers: op.buffers.iter().map(|usage| usage.view.range()).collect(),
            })
        })
        .collect();
    Assembly {
        calls,
        uploads: upload_bytes(&operations),
    }
}

fn refuse_with_later_list(rig: &mut Rig, frame: &mut OffscreenFrame) {
    let view = Arc::new(PropertyLayer::default());
    frame
        .records
        .push(list(TARGET, &view, vec![item(UNKNOWN_RENDERER, alpha())]));
    assert_later_refusal(rig, frame);
    drop(frame.records.pop().unwrap());
}

fn check_swapped_lists(second_target: TextureId, with_failure: bool) {
    let mut warm = noop();
    let mut frame = order_frame(&mut warm, second_target);
    let original = assemble(&mut warm, &frame);
    frame.records.swap(0, 1);
    if with_failure {
        refuse_with_later_list(&mut warm, &mut frame);
    }
    let actual = assemble(&mut warm, &frame);
    let mut cold = noop();
    lists_frame(&mut cold);
    let expected = assemble(&mut cold, &frame);
    assert_ne!(
        original.calls, expected.calls,
        "swap must change draw order"
    );
    assert_ne!(
        original.uploads, expected.uploads,
        "swap must change constant placement"
    );
    assert_eq!(actual, expected);
}

fn check_restored_lists(second_target: TextureId) {
    let mut warm = noop();
    let mut frame = order_frame(&mut warm, second_target);
    let original = assemble(&mut warm, &frame);
    frame.records.swap(0, 1);
    refuse_with_later_list(&mut warm, &mut frame);
    // Restore the order before a successful swapped build can replace the retained lists.
    frame.records.swap(0, 1);
    assert_eq!(assemble(&mut warm, &frame), original);
}

#[test]
fn swapped_lists_on_shared_target_match_fresh_assembly() {
    check_swapped_lists(TARGET, false);
}

#[test]
fn swapped_lists_on_distinct_targets_match_fresh_assembly() {
    check_swapped_lists(OTHER, false);
}

#[test]
fn retried_swapped_lists_on_shared_target_match_fresh_assembly() {
    check_swapped_lists(TARGET, true);
}

#[test]
fn retried_swapped_lists_on_distinct_targets_match_fresh_assembly() {
    check_swapped_lists(OTHER, true);
}

#[test]
fn restored_lists_on_shared_target_match_original_after_refusal() {
    check_restored_lists(TARGET);
}

#[test]
fn restored_lists_on_distinct_targets_match_original_after_refusal() {
    check_restored_lists(OTHER);
}
