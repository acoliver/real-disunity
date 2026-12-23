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
        pop_of: None,
        clip_rect: [0, 0, 5, 3],
    }
}

#[test]
fn stream_snapshot_resolves_to_an_independent_top_row_quad_slot() {
    use worldrunner_render_plan::{SceneTexture, TexelFormat, TextureColorSpace};
    use worldrunner_world_simulation::{
        graphics::RenderTextureId, presentation::CoverageTexture, ui::UiTexture,
    };
    let frame = stream_frame();
    let graphic = |texture, hierarchy_order| UiDraw {
        kind: if matches!(texture, UiTexture::Coverage(_)) {
            UiDrawKind::Text
        } else {
            UiDrawKind::Graphic
        },
        texture: Some(texture),
        hierarchy_order,
        ..stream_draw(&frame)
    };
    let target = RenderTextureId::from_bits(9);
    let mut material = graphic(UiTexture::Image(7), 4);
    material.material = Some(worldrunner_world_simulation::ui::presentation::UiMaterial {
        id: worldrunner_world_simulation::graphics::MaterialId::from_bits(3),
        generation: 1,
    });
    let plan = UiPresentation {
        draws: vec![
            stream_draw(&frame),
            graphic(UiTexture::Image(7), 1),
            graphic(UiTexture::Coverage(7), 2),
            graphic(UiTexture::Target(target), 3),
            material,
        ],
        coverage: [(
            7,
            CoverageTexture {
                width: 1,
                height: 1,
                bytes: vec![255].into(),
            },
        )]
        .into(),
        streams: [(frame.key().id, frame.clone())].into(),
        ..UiPresentation::default()
    };
    let images = [(
        7,
        std::sync::Arc::new(SceneTexture::Texels {
            format: TexelFormat::Rgba8Unorm,
            color_space: TextureColorSpace::Linear,
            width: 1,
            height: 1,
            mips: 1,
            bytes: vec![255; 4].into(),
        }),
    )]
    .into();
    let layers = plan.layers([5, 3], 4096);
    let overlay = UiOverlay::from_presentation(&plan, &images, &layers)
        .expect("valid stream snapshot is retained");
    assert_eq!(overlay.quads.len(), 5);
    assert_eq!(overlay.texture_indices[&UiTexture::Image(7)], 0);
    assert_eq!(overlay.texture_indices[&UiTexture::Coverage(7)], 1);
    assert_eq!(overlay.quads[4].texture, Some(2));
    assert_eq!(overlay.layer, Some(2));
    assert_eq!(overlay.targets(), &[target]);
    assert_eq!(overlay.quads[3].texture, Some(3));
    for (actual, expected) in overlay.quads[3].uv_rect.into_iter().zip([0., 1., 1., 0.]) {
        assert!((actual - expected).abs() < f32::EPSILON);
    }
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

#[test]
fn missing_revision_and_invalid_stream_geometry_are_rejected() {
    let frame = stream_frame();
    let mut missing = stream_draw(&frame);
    missing.kind = UiDrawKind::StreamImage(UiStreamFrameKey {
        revision: NonZeroU64::new(2).unwrap(),
        ..frame.key()
    });
    let mut depth = stream_draw(&frame);
    depth.depth_test = true;
    let mut triangle = stream_draw(&frame);
    triangle.triangle_uv = Some([[0., 0.], [0., 1.], [1., 1.]]);
    for draw in [missing, depth, triangle] {
        let plan = UiPresentation {
            draws: vec![draw],
            streams: [(frame.key().id, frame.clone())].into(),
            ..UiPresentation::default()
        };
        let layers = plan.layers([5, 3], 4096);
        assert!(UiOverlay::from_presentation(&plan, &BTreeMap::new(), &layers).is_err());
    }
}
