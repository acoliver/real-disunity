use super::UiOverlay;
use std::collections::BTreeMap;
use worldrunner_world_simulation::graphics::MaterialId;
use worldrunner_world_simulation::ui::presentation::{
    UiDraw, UiDrawKind, UiLayers, UiMaterial, UiPresentation,
};
use worldrunner_world_simulation::ui::{UiExtraUv, UiTexture};

const VIEWPORT: [u32; 2] = [64, 32];

fn draw(material: Option<UiMaterial>, rect: [f32; 4], order: (i32, usize)) -> UiDraw {
    let [x, y, width, height] = rect;
    UiDraw {
        canvas_camera: None,
        kind: UiDrawKind::Graphic,
        depth_test: false,
        triangle_uv: None,
        corners: [
            [x, y, 0.],
            [x + width, y, 0.],
            [x + width, y + height, 0.],
            [x, y + height, 0.],
        ],
        uv_rect: [0., 0., 1., 1.],
        color: [1.; 4],
        desaturation: 0.,
        gamma: 1.0,
        distance_field: None,
        corner_colors: None,
        extra_uv: Default::default(),
        texture: material.map(|_| UiTexture::Image(9)),
        material,
        sorting_layer: 3,
        sorting_order: order.0,
        hierarchy_order: order.1,
        clip_rect: [0, 0, VIEWPORT[0], VIEWPORT[1]],
    }
}

fn material(bits: u64) -> UiMaterial {
    UiMaterial {
        id: MaterialId::from_bits(bits),
        generation: 1,
    }
}

#[test]
fn a_run_becomes_one_quad_at_the_sort_key_of_its_first_draw() {
    let (a, b) = (material(1), material(2));
    let plan = UiPresentation {
        draws: vec![
            draw(None, [0., 0., 4., 4.], (1, 0)),
            draw(Some(a), [10., 4., 8., 6.], (2, 5)),
            draw(Some(b), [20., 8., 10., 6.], (2, 6)),
            draw(None, [0., 0., 4., 4.], (3, 0)),
        ],
        ..UiPresentation::default()
    };
    let layers = plan.layers(VIEWPORT, 4096);
    assert_eq!(layers.runs.len(), 1);
    let overlay = UiOverlay::from_presentation(&plan, &BTreeMap::new(), &layers).unwrap();
    assert_eq!(overlay.quads.len(), 3);
    let keys: Vec<_> = overlay
        .quads
        .iter()
        .map(|q| (q.sorting_layer, q.sorting_order, q.hierarchy_order))
        .collect();
    assert_eq!(keys, [(3, 1, 0), (3, 2, 5), (3, 3, 0)]);
    let run = &overlay.quads[1];
    assert_eq!(run.texture, overlay.layer);
    assert!(overlay.shows_layers());
    let corners = run.corners.unwrap();
    near(&corners[0], &[10., 4., 0.]);
    near(&corners[2], &[30., 14., 0.]);
    // The run sits at the atlas origin; the atlas rows are bottom first, so the top edge of
    // the run reads the larger v.
    near(&run.uv_rect, &[0., 10. / 32., 20. / 64., 0.]);
    near(&run.tint, &[1.; 4]);
    assert_eq!(run.clip_rect, None);
}

fn near(actual: &[f32], expected: &[f32]) {
    assert_eq!(actual.len(), expected.len());
    for (a, e) in actual.iter().zip(expected) {
        assert!((a - e).abs() < 1e-6, "{actual:?} is not {expected:?}");
    }
}

#[cfg(all(feature = "test-support", target_os = "linux"))]
#[test]
fn layer_stand_in_source_is_exactly_transparent_linear_point_clamp_texel() {
    let source = super::layer_stand_in();
    assert!(super::is_layer_stand_in(&source));
    assert!(!super::is_layer_stand_in(
        &worldrunner_render_plan::SceneTexture::Texels {
            format: worldrunner_render_plan::TexelFormat::Rgba8Unorm,
            color_space: worldrunner_render_plan::TextureColorSpace::Linear,
            width: 1,
            height: 1,
            mips: 1,
            bytes: vec![1, 0, 0, 0].into(),
        }
    ));
}

#[test]
fn a_plan_without_runs_has_no_layer_texture() {
    let plan = UiPresentation {
        draws: vec![draw(None, [0., 0., 4., 4.], (0, 0))],
        ..UiPresentation::default()
    };
    let layers = plan.layers(VIEWPORT, 4096);
    let overlay = UiOverlay::from_presentation(&plan, &BTreeMap::new(), &layers).unwrap();
    assert_eq!(overlay.quads.len(), 1);
    assert!(!overlay.shows_layers());
    assert!(overlay.textures.is_empty());
}

#[test]
fn a_material_draw_outside_every_run_has_no_quad() {
    let plan = UiPresentation {
        draws: vec![
            draw(None, [0., 0., 4., 4.], (0, 0)),
            draw(Some(material(1)), [100., 100., 4., 4.], (1, 0)),
        ],
        ..UiPresentation::default()
    };
    let layers = plan.layers(VIEWPORT, 4096);
    assert!(layers.runs.is_empty());
    let overlay = UiOverlay::from_presentation(&plan, &BTreeMap::new(), &layers).unwrap();
    assert_eq!(overlay.quads.len(), 1);
}

#[test]
fn runs_in_a_grown_atlas_sample_their_own_rectangles_of_it() {
    let a = material(1);
    let plan = UiPresentation {
        draws: vec![
            draw(Some(a), [0., 0., 64., 32.], (1, 0)),
            draw(None, [0., 0., 4., 4.], (2, 0)),
            draw(Some(a), [0., 0., 64., 32.], (3, 0)),
        ],
        ..UiPresentation::default()
    };
    let layers = plan.layers(VIEWPORT, 4096);
    assert_eq!(layers.runs.len(), 2);
    assert_ne!(
        layers.atlas_size, VIEWPORT,
        "two screens need a larger atlas"
    );
    let overlay = UiOverlay::from_presentation(&plan, &BTreeMap::new(), &layers).unwrap();
    let atlas = glam::UVec2::from(layers.atlas_size).as_vec2().to_array();
    let mut sampled: Vec<_> = overlay
        .quads
        .iter()
        .filter(|quad| quad.sorting_order != 2)
        .map(|quad| quad.uv_rect)
        .collect();
    sampled.sort_by(|left, right| left.partial_cmp(right).unwrap());
    let mut expected: Vec<_> = layers
        .runs
        .iter()
        .map(|run| {
            let [x, y, width, height] = glam::UVec4::from(run.atlas).as_vec4().to_array();
            [
                x / atlas[0],
                (y + height) / atlas[1],
                (x + width) / atlas[0],
                y / atlas[1],
            ]
        })
        .collect();
    expected.sort_by(|left, right| left.partial_cmp(right).unwrap());
    assert_eq!(sampled, expected);
}

#[test]
fn back_buffer_rejects_an_unresolved_mask_identity() {
    let mut masked = draw(None, [0., 0., 4., 4.], (1, 0));
    masked.kind = UiDrawKind::BackBuffer(worldrunner_world_simulation::ui::presentation::UiBlur {
        radius_px: 150.,
        scale: glam::Vec2::ONE,
    });
    masked.texture = Some(UiTexture::Image(42));
    let plan = UiPresentation {
        draws: vec![masked],
        ..UiPresentation::default()
    };
    let error =
        UiOverlay::from_presentation(&plan, &BTreeMap::new(), &UiLayers::default()).unwrap_err();
    assert!(matches!(
        error,
        crate::dynamic::DynamicError::InvalidQuad {
            field: "unresolved UI texture identity",
            ..
        }
    ));
}

#[test]
fn tint_error_reports_rejected_rgba_at_the_overlay_index() {
    let good = draw(None, [0., 0., 4., 4.], (0, 0));
    let mut plan = UiPresentation {
        draws: vec![good.clone(), good],
        ..UiPresentation::default()
    };
    for tint in [
        [1., 0., 0.5, 1.25],
        [-0.1, 1., 0., 0.5],
        [1., 1., f32::NAN, 1.],
        [0., f32::INFINITY, 1., 1.],
    ] {
        plan.draws[1].color = tint;
        let error = UiOverlay::from_presentation(&plan, &BTreeMap::new(), &UiLayers::default())
            .unwrap_err();
        assert_eq!(
            error.to_string(),
            format!("dynamic quad 1 has invalid tint {tint:?}")
        );
    }
}

#[test]
fn tint_from_canvas_mesh_reaches_player_overlay_with_hdr_rgb_and_bounded_opacity() {
    use worldrunner_world_simulation::ui::{
        Canvas, CanvasMode, CanvasRenderer, FontBook, RectTransform, UiGeometry, UiLimits,
        UiVertex, contribution::extract_ui,
    };
    use worldrunner_world_simulation::{ComponentDesc, ObjectDesc, World, WorldSettings};

    let mut world = World::new(WorldSettings::default()).unwrap();
    let root = world.create_object(ObjectDesc::default()).unwrap();
    let canvas = Canvas {
        mode: CanvasMode::ScreenSpaceOverlay,
        ..Canvas::default()
    };
    let vertices = [[0., 0.], [0., 1.], [1., 1.], [1., 0.]].map(|uv| UiVertex {
        position: [uv[0] * 8., uv[1] * 8., 0.],
        normal: [0.; 3],
        uv,
        color: [1.; 4],
        extra_uv: UiExtraUv::default(),
    });
    let mesh = UiGeometry::new(vertices.to_vec(), vec![0, 1, 2, 2, 3, 0]).unwrap();
    let renderer = CanvasRenderer {
        geometry: Some(mesh.into()),
        color: [2., -0.25, 0.5, 1.25],
        ..CanvasRenderer::default()
    };
    for desc in [
        ComponentDesc::RectTransform(RectTransform::default()),
        ComponentDesc::Canvas(canvas),
        ComponentDesc::CanvasRenderer(renderer),
    ] {
        world.add_component(root, desc).unwrap();
    }
    let fonts = FontBook::new(UiLimits::default()).unwrap();
    let plan = extract_ui(&world, &fonts, VIEWPORT).unwrap();
    let overlay = UiOverlay::new(plan).unwrap();
    assert_eq!(overlay.quad_count(), 1);
    near(&overlay.quads[0].tint, &[2., 0., 0.5, 1.]);
}
