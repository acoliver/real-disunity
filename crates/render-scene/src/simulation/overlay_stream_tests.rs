use super::UiOverlay;
use std::{collections::BTreeMap, num::NonZeroU64, sync::Arc};
use worldrunner_world_simulation::ui::{
    UiStreamFrame, UiStreamFrameKey, UiStreamImageId,
    presentation::{UiDraw, UiDrawKind, UiLayers, UiPresentation},
};

fn stream_frame() -> UiStreamFrame {
    UiStreamFrame::new(
        UiStreamFrameKey {
            id: UiStreamImageId(7),
            revision: NonZeroU64::new(1).unwrap(),
        },
        glam::UVec2::new(5, 3),
        [
            Arc::new(vec![16; 15]),
            Arc::new(vec![128; 6]),
            Arc::new(vec![128; 6]),
        ],
    )
    .unwrap()
}

fn stream_draw(frame: &UiStreamFrame) -> UiDraw {
    UiDraw {
        canvas_camera: None,
        kind: UiDrawKind::StreamImage(frame.key()),
        depth_test: false,
        triangle_uv: None,
        corners: [[0., 0., 0.], [5., 0., 0.], [5., 3., 0.], [0., 3., 0.]],
        uv_rect: [0., 0., 1., 1.],
        color: [1.; 4],
        desaturation: 0.,
        gamma: 1.7,
        extra_uv: Default::default(),
        distance_field: None,
        corner_colors: None,
        texture: None,
        material: None,
        sorting_layer: 0,
        sorting_order: 0,
        hierarchy_order: 0,
        clip_rect: [0, 0, 5, 3],
    }
}

#[test]
fn stream_snapshot_resolves_to_an_independent_top_row_quad_slot() {
    let frame = stream_frame();
    let plan = UiPresentation {
        draws: vec![stream_draw(&frame)],
        streams: [(frame.key().id, frame.clone())].into(),
        ..UiPresentation::default()
    };
    let overlay = UiOverlay::from_presentation(&plan, &BTreeMap::new(), &UiLayers::default())
        .expect("valid stream snapshot is retained");
    assert_eq!(overlay.streams, [frame]);
    assert_eq!(overlay.quads[0].stream_slot, Some(0));
    assert_eq!(overlay.quads[0].texture, None);
    for (actual, expected) in overlay.quads[0].uv_rect.into_iter().zip([0., 0., 1., 1.]) {
        assert!((actual - expected).abs() < f32::EPSILON);
    }
    assert!((overlay.quads[0].gamma - 1.7).abs() < f32::EPSILON);
}

#[test]
fn stream_validation_happens_before_layer_routing() {
    let frame = stream_frame();
    let mut draw = stream_draw(&frame);
    draw.material = Some(worldrunner_world_simulation::ui::presentation::UiMaterial {
        id: worldrunner_world_simulation::graphics::MaterialId::from_bits(3),
        generation: 1,
    });
    let plan = UiPresentation {
        draws: vec![draw],
        streams: [(frame.key().id, frame)].into(),
        ..UiPresentation::default()
    };
    assert!(UiOverlay::from_presentation(&plan, &BTreeMap::new(), &UiLayers::default()).is_err());
}
