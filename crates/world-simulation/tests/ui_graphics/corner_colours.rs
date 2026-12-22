//! Per-corner vertex colours: a quad keeps each corner's colour, and a presentation draw
//! reconstructs the colour at each corner from `color` times `corner_colors`.
use super::*;
use worldrunner_world_simulation::ui::UiGraphicQuad;

use worldrunner_world_simulation::ui::{
    FontBook, UiLimits, contribution::extract_ui, presentation::UiPresentation,
};

/// Distinct colours for the four corners of a quad: lower left, lower right, upper right
/// and upper left, in the order `UiGraphicQuad::colors` uses.
const CORNERS: [[f32; 4]; 4] = [
    [1., 0.25, 0., 1.],
    [0.5, 1., 0.25, 0.5],
    [0.25, 0.5, 1., 0.75],
    [1., 1., 1., 0.25],
];

fn coloured_vertices(positions: [[f32; 3]; 4], uvs: [[f32; 2]; 4]) -> Vec<UiVertex> {
    positions
        .into_iter()
        .zip(uvs)
        .zip(CORNERS)
        .map(|((position, uv), color)| UiVertex {
            position,
            normal: [0.; 3],
            uv,
            color,
            extra_uv: UiExtraUv::default(),
        })
        .collect()
}

fn graphic_quad(
    vertices: Vec<UiVertex>,
    indices: Vec<u32>,
    renderer: CanvasRenderer,
) -> worldrunner_world_simulation::ui::UiGraphicQuad {
    let (mut world, canvas) = canvas_world(CanvasMode::ScreenSpaceOverlay);
    let object = element(&mut world, canvas);
    draw(
        &mut world,
        object,
        CanvasRenderer {
            geometry: Some(geometry(vertices, indices)),
            ..renderer
        },
    );
    let found = graphics(&world);
    assert_eq!(found.len(), 1);
    assert!(found[0].triangles.is_empty());
    assert_eq!(found[0].quads.len(), 1);
    found[0].quads[0]
}

fn usual_winding_quad() -> UiGraphicQuad {
    // Lower left, upper left, upper right, lower right.
    let vertices = coloured_vertices(
        [
            [-50., -50., 0.],
            [-50., 50., 0.],
            [50., 50., 0.],
            [50., -50., 0.],
        ],
        [[0., 0.], [0., 1.], [1., 1.], [1., 0.]],
    );
    graphic_quad(vertices, vec![0, 1, 2, 2, 3, 0], CanvasRenderer::default())
}

fn assert_corner_colours(quad: &UiGraphicQuad) {
    for (actual, expected) in quad.colors.iter().zip(CORNERS) {
        near(actual, &expected);
    }
}

/// The colours of `usual_winding_quad` in corner order: the vertices are listed lower left,
/// upper left, upper right, lower right, and the corners run lower left, lower right, upper
/// right, upper left.
fn usual_winding_colours() -> [[f32; 4]; 4] {
    [CORNERS[0], CORNERS[3], CORNERS[2], CORNERS[1]]
}

#[test]
fn a_quad_with_four_vertex_colours_keeps_each_at_its_corner() {
    let quad = usual_winding_quad();
    for (actual, expected) in quad.colors.iter().zip(usual_winding_colours()) {
        near(actual, &expected);
    }
}

#[test]
fn the_other_winding_keeps_each_vertex_colour_at_its_corner() {
    let vertices = coloured_vertices(
        [
            [-50., -50., 0.],
            [-50., 50., 0.],
            [50., 50., 0.],
            [50., -50., 0.],
        ],
        [[0., 0.], [0., 1.], [1., 1.], [1., 0.]],
    );
    let quad = graphic_quad(vertices, vec![0, 1, 2, 0, 2, 3], CanvasRenderer::default());
    for (actual, expected) in quad.colors.iter().zip(usual_winding_colours()) {
        near(actual, &expected);
    }
}

#[test]
fn vertices_listed_around_the_quad_keep_each_colour_at_its_corner() {
    let vertices = coloured_vertices(
        [
            [-50., -50., 0.],
            [50., -50., 0.],
            [50., 50., 0.],
            [-50., 50., 0.],
        ],
        [[0., 0.], [1., 0.], [1., 1.], [0., 1.]],
    );
    let quad = graphic_quad(vertices, vec![0, 1, 2, 2, 3, 0], CanvasRenderer::default());
    assert_corner_colours(&quad);
}

#[test]
fn the_renderer_colour_and_inherited_alpha_multiply_every_corner() {
    let vertices = coloured_vertices(
        [
            [-50., -50., 0.],
            [-50., 50., 0.],
            [50., 50., 0.],
            [50., -50., 0.],
        ],
        [[0., 0.], [0., 1.], [1., 1.], [1., 0.]],
    );
    let quad = graphic_quad(
        vertices,
        vec![0, 1, 2, 2, 3, 0],
        CanvasRenderer {
            color: [2., 0.5, 1., 0.5],
            alpha: 0.5,
            ..CanvasRenderer::default()
        },
    );
    // Renderer colour [2, 0.5, 1, 0.5] with alpha 0.5 gives the tint [2, 0.5, 1, 0.25], and
    // products above 1 are kept. Corners run lower left, lower right, upper right, upper
    // left, so the vertex colours are CORNERS in input order 0, 3, 2, 1.
    let expected = [
        [2., 0.125, 0., 0.25],
        [2., 0.5, 1., 0.0625],
        [0.5, 0.25, 1., 0.1875],
        [1., 0.5, 0.25, 0.125],
    ];
    for (actual, want) in quad.colors.iter().zip(expected) {
        near(actual, &want);
    }
}

fn presentation_draws(
    world: &World,
) -> Vec<worldrunner_world_simulation::ui::presentation::UiDraw> {
    let fonts = FontBook::new(UiLimits::default()).unwrap();
    let plan = extract_ui(world, &fonts, VIEWPORT).unwrap();
    UiPresentation::from_plan(&plan).draws
}

fn assert_draw_colours(
    draw: &worldrunner_world_simulation::ui::presentation::UiDraw,
    expected: [[f32; 4]; 4],
) {
    let corners = draw
        .corner_colors
        .expect("a non-uniform quad carries corner colours");
    for (index, colour) in expected.iter().enumerate() {
        let multiplier = corners[index];
        for channel in multiplier {
            assert!(
                channel.is_finite() && (0. ..=1.).contains(&channel),
                "multiplier {multiplier:?} for corner {index}"
            );
        }
        let rebuilt: [f32; 4] =
            std::array::from_fn(|channel| draw.color[channel] * multiplier[channel]);
        near(&rebuilt, colour);
    }
}

#[test]
fn presentation_reconstructs_each_corner_colour_from_its_multipliers() {
    let (mut world, canvas) = canvas_world(CanvasMode::ScreenSpaceOverlay);
    let object = element(&mut world, canvas);
    let vertices = coloured_vertices(
        [
            [-50., -50., 0.],
            [-50., 50., 0.],
            [50., 50., 0.],
            [50., -50., 0.],
        ],
        [[0., 0.], [0., 1.], [1., 1.], [1., 0.]],
    );
    draw(
        &mut world,
        object,
        CanvasRenderer {
            geometry: Some(geometry(vertices, vec![0, 1, 2, 2, 3, 0])),
            ..CanvasRenderer::default()
        },
    );
    let draws = presentation_draws(&world);
    assert_eq!(draws.len(), 1);
    assert_draw_colours(&draws[0], usual_winding_colours());
}

#[test]
fn presentation_keeps_multipliers_in_range_above_one_and_at_zero() {
    let (mut world, canvas) = canvas_world(CanvasMode::ScreenSpaceOverlay);
    let object = element(&mut world, canvas);
    let mut vertices = coloured_vertices(
        [
            [-50., -50., 0.],
            [-50., 50., 0.],
            [50., 50., 0.],
            [50., -50., 0.],
        ],
        [[0., 0.], [0., 1.], [1., 1.], [1., 0.]],
    );
    // One vertex above 1 and the blue channel 0 at every corner. The vertices are
    // listed lower left, upper left, upper right, lower right.
    vertices[0].color = [2., 0.5, 0., 1.];
    vertices[1].color = [1., 0.5, 0., 0.75];
    vertices[2].color = [0.5, 1., 0., 0.5];
    vertices[3].color = [0.25, 1., 0., 0.25];
    draw(
        &mut world,
        object,
        CanvasRenderer {
            geometry: Some(geometry(vertices, vec![0, 1, 2, 2, 3, 0])),
            ..CanvasRenderer::default()
        },
    );
    let draws = presentation_draws(&world);
    assert_eq!(draws.len(), 1);
    // Corner order: lower left, lower right, upper right, upper left.
    let expected = [
        [2., 0.5, 0., 1.],
        [0.25, 1., 0., 0.25],
        [0.5, 1., 0., 0.5],
        [1., 0.5, 0., 0.75],
    ];
    assert_draw_colours(&draws[0], expected);
    assert!(draws[0].color[0] > 1., "color carries the maximum, above 1");
    assert_eq!(draws[0].color[2], 0.);
    for multiplier in draws[0].corner_colors.unwrap() {
        assert_eq!(
            multiplier[2], 1.,
            "a channel 0 everywhere uses multiplier 1"
        );
    }
}

#[test]
fn a_uniform_quad_keeps_corner_colors_none_and_its_colour() {
    let (mut world, canvas) = canvas_world(CanvasMode::ScreenSpaceOverlay);
    let object = element(&mut world, canvas);
    let mut vertices = quad_vertices([0., 1.], [0., 1.]);
    for vertex in &mut vertices {
        vertex.color = [0.5, 0.25, 0.75, 0.5];
    }
    draw(
        &mut world,
        object,
        CanvasRenderer {
            geometry: Some(geometry(vertices, vec![0, 1, 2, 2, 3, 0])),
            ..CanvasRenderer::default()
        },
    );
    let draws = presentation_draws(&world);
    assert_eq!(draws.len(), 1);
    assert_eq!(draws[0].corner_colors, None);
    near(&draws[0].color, &[0.5, 0.25, 0.75, 0.5]);
}

#[test]
fn a_loose_triangle_keeps_its_three_colours() {
    let (mut world, canvas) = canvas_world(CanvasMode::ScreenSpaceOverlay);
    let object = element(&mut world, canvas);
    let mut vertices = quad_vertices([0., 1.], [0., 1.]);
    vertices[0].color = [1., 0., 0., 1.];
    vertices[1].color = [0., 1., 0., 0.5];
    vertices[2].color = [0., 0., 1., 0.25];
    draw(
        &mut world,
        object,
        CanvasRenderer {
            geometry: Some(geometry(vertices, vec![0, 1, 2])),
            ..CanvasRenderer::default()
        },
    );
    let draws = presentation_draws(&world);
    assert_eq!(draws.len(), 1);
    assert!(draws[0].triangle_uv.is_some());
    let expected = [
        [1., 0., 0., 1.],
        [0., 1., 0., 0.5],
        [0., 0., 1., 0.25],
        [0., 0., 1., 0.25],
    ];
    assert_draw_colours(&draws[0], expected);
}

#[test]
fn a_vertical_gradient_cut_in_half_takes_the_midpoint_colour_at_the_cut() {
    let (mut world, canvas) = canvas_world(CanvasMode::ScreenSpaceOverlay);
    let object = element(&mut world, canvas);
    // Bottom corners dark, top corners light: a vertical gradient.
    let mut vertices = quad_vertices([0., 1.], [0., 1.]);
    // quad_vertices lists lower left, upper left, upper right, lower right.
    vertices[0].color = [0., 0., 0., 1.];
    vertices[1].color = [1., 1., 1., 1.];
    vertices[2].color = [1., 1., 1., 1.];
    vertices[3].color = [0., 0., 0., 1.];
    draw(
        &mut world,
        object,
        CanvasRenderer {
            geometry: Some(geometry(vertices, vec![0, 1, 2, 2, 3, 0])),
            clip_rect: Some([-50., 0., 100., 50.]),
            ..CanvasRenderer::default()
        },
    );
    let found = graphics(&world);
    assert_eq!(found.len(), 1);
    assert_eq!(found[0].quads.len(), 1);
    let quad = found[0].quads[0];
    // The clip keeps the top half (y from 0 to 50 in local space). The two new
    // bottom corners sit at the middle of the gradient and take the midpoint colour.
    for (corner, expected) in [
        (quad.corners[0], [350., 300., 0.]),
        (quad.corners[1], [450., 300., 0.]),
    ] {
        near(&corner, &expected);
    }
    near(&quad.colors[0], &[0.5, 0.5, 0.5, 1.]);
    near(&quad.colors[1], &[0.5, 0.5, 0.5, 1.]);
    near(&quad.colors[2], &[1., 1., 1., 1.]);
    near(&quad.colors[3], &[1., 1., 1., 1.]);
}
