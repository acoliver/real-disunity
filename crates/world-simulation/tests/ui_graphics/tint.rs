//! Drawn tints stay renderable whatever the authored colour and alpha, and the stored renderer is
//! not changed by drawing it.
use super::*;

const MAX: f32 = worldrunner_world_simulation::ui::tint::MAX_RGB;

fn drawn_with(mut renderer: CanvasRenderer, group_alpha: Option<f32>) -> Vec<UiGraphic> {
    let (mut world, canvas) = canvas_world(CanvasMode::ScreenSpaceOverlay);
    if let Some(alpha) = group_alpha {
        let group = CanvasGroup {
            alpha,
            ..CanvasGroup::default()
        };
        world
            .add_component(canvas, ComponentDesc::CanvasGroup(group))
            .unwrap();
    }
    let object = element(&mut world, canvas);
    renderer.graphic_texture = None;
    let stored = renderer.clone();
    draw(&mut world, object, renderer);
    let found = graphics(&world);
    let ComponentDesc::CanvasRenderer(kept) = world
        .published_components()
        .find_map(|c| matches!(c.desc, ComponentDesc::CanvasRenderer(_)).then(|| c.desc.clone()))
        .unwrap()
    else {
        unreachable!()
    };
    assert_eq!(kept.color.map(f32::to_bits), stored.color.map(f32::to_bits));
    assert_eq!(kept.alpha.to_bits(), stored.alpha.to_bits());
    found
}

fn renderable(tint: [f32; 4]) -> bool {
    let decoded = |c: f32| ((c + 0.055) / 1.055).powf(2.4);
    tint.iter().all(|c| c.is_finite() && *c >= 0.)
        && tint[..3].iter().all(|c| decoded(*c).is_finite())
        && tint[3] <= 1.
}

#[test]
fn a_quad_tint_is_clamped_to_what_the_renderer_accepts() {
    let hostile = CanvasRenderer {
        color: [-1., f32::NAN, 3., 9.],
        alpha: 7.,
        ..renderer(unit_quad())
    };
    let found = drawn_with(hostile, Some(0.5));
    for color in found[0].quads[0].colors {
        near(&color, &[0., 0., 3., 0.5]);
    }
}

#[test]
fn infinite_and_overflowing_channels_become_finite() {
    let hostile = CanvasRenderer {
        color: [f32::INFINITY, MAX, f32::NEG_INFINITY, f32::INFINITY],
        alpha: f32::INFINITY,
        ..renderer(unit_quad())
    };
    for color in drawn_with(hostile, None)[0].quads[0].colors {
        assert!(renderable(color), "{color:?}");
        assert_eq!(
            color.map(f32::to_bits),
            [MAX, MAX, 0., 1.].map(f32::to_bits)
        );
    }

    let mut vertices = quad_vertices([0., 1.], [0., 1.]);
    for vertex in &mut vertices {
        vertex.color = [MAX; 4];
    }
    let big = CanvasRenderer {
        color: [MAX; 4],
        ..renderer(geometry(vertices, vec![0, 1, 2, 2, 3, 0]))
    };
    for color in drawn_with(big, None)[0].quads[0].colors {
        assert_eq!(
            color.map(f32::to_bits),
            [MAX, MAX, MAX, 1.].map(f32::to_bits)
        );
    }
}

#[test]
fn vertex_colour_composes_with_renderer_and_group_alpha() {
    let mut vertices = quad_vertices([0., 1.], [0., 1.]);
    vertices[0].color = [-0.5, 2., f32::NEG_INFINITY, 4.];
    let tinted = CanvasRenderer {
        color: [1., 0.5, 1., 0.5],
        alpha: 3.,
        ..renderer(geometry(vertices, vec![0, 1, 2, 2, 3, 0]))
    };
    let colors = drawn_with(tinted, Some(0.5))[0].quads[0].colors;
    near(&colors[0], &[0., 1., 0., 0.25]);
    for color in &colors[1..] {
        near(color, &[1., 0.5, 1., 0.25]);
    }
}

#[test]
fn a_negative_zero_or_cancelled_alpha_draws_nothing() {
    for alpha in [-2., 0., f32::NEG_INFINITY] {
        let gone = CanvasRenderer {
            alpha,
            ..renderer(unit_quad())
        };
        assert!(drawn_with(gone, None).is_empty(), "alpha {alpha}");
    }
    let nan_product = CanvasRenderer {
        alpha: f32::INFINITY,
        ..renderer(unit_quad())
    };
    assert!(drawn_with(nan_product, Some(0.)).is_empty());
}

#[test]
fn unpaired_triangles_get_the_same_renderable_tint() {
    let mut vertices = quad_vertices([0., 1.], [0., 1.]);
    vertices[0].color = [-1., 5., f32::NEG_INFINITY, 2.];
    vertices[1].color = [0.5; 4];
    vertices[2].color = [f32::INFINITY, 1., 1., -3.];
    let tinted = CanvasRenderer {
        color: [2., -1., 1., 6.],
        alpha: 2.,
        ..renderer(geometry(vertices, vec![0, 1, 2]))
    };
    let found = drawn_with(tinted, None);
    assert!(found[0].quads.is_empty());
    let [triangle] = found[0].triangles.as_slice() else {
        panic!("expected one triangle")
    };
    near(&triangle[0].color, &[0., 0., 0., 1.]);
    near(&triangle[1].color, &[1., 0., 0.5, 0.5]);
    assert_eq!(
        triangle[2].color.map(f32::to_bits),
        [MAX, 0., 1., 0.].map(f32::to_bits)
    );
    for vertex in triangle {
        assert!(renderable(vertex.color), "{:?}", vertex.color);
    }
}

#[test]
fn appended_frame_quads_are_renderable_for_hostile_authoring() {
    let (mut world, canvas) = canvas_world(CanvasMode::ScreenSpaceOverlay);
    world
        .add_component(canvas, ComponentDesc::Camera(Camera::default()))
        .unwrap();
    let object = element(&mut world, canvas);
    let mut vertices = quad_vertices([0., 1.], [0., 1.]);
    vertices[0].color = [-1., f32::INFINITY, 9., 9.];
    draw(
        &mut world,
        object,
        CanvasRenderer {
            color: [4., -1., f32::NAN, 12.],
            alpha: 5.,
            ..renderer(geometry(vertices, vec![0, 1, 2, 2, 3, 0]))
        },
    );
    let mut plan = extract_world(&world, VIEWPORT).unwrap();
    append_graphics(&mut plan, &graphics(&world)).unwrap();
    assert!(!plan.quads.is_empty());
    for quad in &plan.quads {
        assert!(renderable(quad.color), "{:?}", quad.color);
    }
}
