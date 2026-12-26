use super::{at, render};
use std::sync::Arc;
use worldrunner_render_plan::world_procedural::{
    WorldProceduralFrame, WorldProceduralMaterial as Material, WorldProceduralVertex as Vertex,
};

fn vertex(x: f32, y: f32, z: f32, uv: [f32; 2], rgba: [u8; 4]) -> Vertex {
    Vertex {
        position_m: [x, y, z],
        srgb_rgba: rgba,
        uv: uv.map(|value| (value * u16::MAX as f32).round() as u16),
    }
}

fn plane(z: f32, rgba: [u8; 4], uv_min: [f32; 2], uv_max: [f32; 2]) -> [Vertex; 6] {
    let corner = |x, y, u, v| vertex(x, y, z, [u, v], rgba);
    [
        corner(-1.0, -1.0, uv_min[0], uv_max[1]),
        corner(1.0, -1.0, uv_max[0], uv_max[1]),
        corner(-1.0, 1.0, uv_min[0], uv_min[1]),
        corner(1.0, 1.0, uv_max[0], uv_min[1]),
        corner(1.0, -1.0, uv_max[0], uv_max[1]),
        corner(-1.0, 1.0, uv_min[0], uv_min[1]),
    ]
}

fn frame(material: Material, z: f32, rgba: [u8; 4]) -> WorldProceduralFrame {
    let mut result = WorldProceduralFrame::default();
    result
        .submit(&plane(z, rgba, [0.0; 2], [1.0; 2]), material)
        .unwrap();
    result
}

fn close(actual: u8, expected: f32, message: &str) {
    assert!(
        (f32::from(actual) - expected).abs() <= 3.0,
        "{message}: actual {actual}, expected {expected:.2}"
    );
}

fn srgb_to_linear(channel: u8) -> f32 {
    let value = f32::from(channel) / 255.0;
    if value <= 0.04045 {
        value / 12.92
    } else {
        ((value + 0.055) / 1.055).powf(2.4)
    }
}

fn linear_to_srgb(value: f32) -> f32 {
    let value = value.clamp(0.0, 1.0);
    if value <= 0.0031308 {
        value * 12.92
    } else {
        1.055 * value.powf(1.0 / 2.4) - 0.055
    }
}

fn blend_channel(source: u8, alpha: f32, background: u8) -> f32 {
    let linear = srgb_to_linear(source) * alpha + srgb_to_linear(background) * (1.0 - alpha);
    linear_to_srgb(linear) * 255.0
}

fn glow(uv: [f32; 2], opacity: f32, falloff: f32, feather: f32) -> f32 {
    let mut total = 0.0;
    for i in -2..=2 {
        for j in -2..=2 {
            let dx = ((uv[0] + i as f32 / 256.0) * 2.0 - 1.0).abs();
            let dy = ((uv[1] + j as f32 / 256.0) * 2.0 - 1.0).abs();
            let rounded = (dx.powf(feather) + dy.powf(feather)).powf(1.0 / feather);
            total += rounded.clamp(0.0, 1.0).powf(falloff) * opacity;
        }
    }
    total / 25.0
}

fn stripe(position: f32, width: f32, thickness: f32, scale: f32) -> f32 {
    let w = width * scale;
    let x0 = position * scale - (w - thickness) * 0.5;
    let x1 = x0 + w;
    let fract = |value: f32| value - value.floor();
    let i0 = thickness * x0.floor() + fract(x0).min(thickness);
    let i1 = thickness * x1.floor() + fract(x1).min(thickness);
    ((i1 - i0) / w).clamp(0.0, 1.0)
}

fn depth_fade(fragment_z: f32, fade_distance: f32) -> f32 {
    let opaque_z = -1.0;
    if fragment_z >= opaque_z {
        1.0
    } else {
        (1.0 - (opaque_z - fragment_z) / fade_distance).clamp(0.0, 1.0)
    }
}

#[test]
fn cell_grid_lines_follow_spacing_and_nonzero_offset() {
    let material = Material::CellGrid {
        fade_distance_m: 1.0,
        glow_opacity: 0.0,
        glow_falloff: 5.0,
        glow_feather: 2.0,
        line_thickness_m: 0.04,
        spacing_m: 0.5,
        line_offset_m: 0.015625,
    };
    let image = render(
        Some(Arc::new(frame(material, -0.8, [255, 255, 255, 64]))),
        1,
    );
    let alpha = f32::from(64u8) / 255.0;
    for (x, y) in [(31usize, 20usize), (20, 32)] {
        let world = if x == 31 {
            (x as f32 + 0.5) / 32.0 - 1.0
        } else {
            1.0 - (y as f32 + 0.5) / 32.0
        };
        let coverage = stripe(world + 0.015625, 0.03125, 0.08, 2.0);
        for channel in 0..3 {
            close(
                at(&image, x, y)[channel],
                blend_channel(255, alpha * 4.0 * coverage, 0),
                "grid stripe",
            );
        }
    }
    let coverage = |column: usize| {
        let world_x = -1.0 + (column as f32 + 0.5) / 32.0;
        stripe(world_x + 0.015625, 0.03125, 0.08, 2.0)
    };
    assert!((coverage(0) - 0.14).abs() < 0.01, "negative x coverage");
    assert_eq!(coverage(28), 0.0, "mid-cell has no stripe");
    assert_eq!(coverage(31), 1.0, "grid stripe centre");
    assert_eq!(at(&image, 28, 20)[..3], [0; 3], "mid-cell has no line");
    assert_eq!(at(&image, 20, 28)[..3], [0; 3], "mid-cell has no line");
}

#[test]
fn cell_grid_glow_is_stronger_near_the_uv_edge() {
    let material = Material::CellGrid {
        fade_distance_m: 1.0,
        glow_opacity: 0.25,
        glow_falloff: 4.0,
        glow_feather: 2.0,
        line_thickness_m: 0.001,
        spacing_m: 1.0,
        line_offset_m: 0.4,
    };
    let image = render(Some(Arc::new(frame(material, -0.8, [180, 100, 40, 96]))), 1);
    let edge = at(&image, 3, 32);
    let center = at(&image, 32, 32);
    let edge_alpha =
        f32::from(96u8) / 255.0 * 4.0 * glow([3.5 / 64.0, 32.5 / 64.0], 0.25, 4.0, 2.0);
    let center_alpha =
        f32::from(96u8) / 255.0 * 4.0 * glow([32.5 / 64.0, 32.5 / 64.0], 0.25, 4.0, 2.0);
    close(edge[0], blend_channel(180, edge_alpha, 0), "edge glow");
    close(
        center[0],
        blend_channel(180, center_alpha, 0),
        "centre glow",
    );
    assert!(edge[0] > center[0], "edge {edge:?}, centre {center:?}");
}

#[test]
fn edge_glow_matches_cubic_alpha_and_half_white_edge_line() {
    let thickness = 0.125;
    let opacity = 0.6;
    let line_opacity = 0.75;
    let material = Material::EdgeGlow {
        fade_distance_m: 1.0,
        glow_opacity: opacity,
        line_thickness: thickness,
        line_opacity,
    };
    let image = render(
        Some(Arc::new(frame(material, -0.8, [180, 100, 40, 160]))),
        1,
    );
    for x in [8usize, 20, 40] {
        let u = (x as f32 + 0.5) / 64.0;
        let alpha = 160.0 / 255.0 * opacity * (u / (1.0 - thickness)).powi(3);
        close(
            at(&image, x, 32)[0],
            blend_channel(180, alpha, 0),
            "cubic range glow",
        );
    }
    let edge = at(&image, 63, 32);
    let expected_alpha = line_opacity;
    for (channel, source) in [180, 100, 40].into_iter().enumerate() {
        let half_white = srgb_to_linear(source) * 0.5 + 0.5;
        let expected = linear_to_srgb(half_white * expected_alpha) * 255.0;
        close(edge[channel], expected, "half-white edge stripe");
    }
}

#[test]
fn both_new_materials_fade_from_unfaded_to_blank_behind_scene_depth() {
    let blank = render(None, 1);
    for material in [
        Material::CellGrid {
            fade_distance_m: 0.5,
            glow_opacity: 0.2,
            glow_falloff: 4.0,
            glow_feather: 2.0,
            line_thickness_m: 0.01,
            spacing_m: 0.5,
            line_offset_m: 0.23,
        },
        Material::EdgeGlow {
            fade_distance_m: 0.5,
            glow_opacity: 0.6,
            line_thickness: 0.1,
            line_opacity: 0.7,
        },
    ] {
        let front = render(Some(Arc::new(frame(material, -0.8, [150, 80, 30, 180]))), 1);
        let partial = render(
            Some(Arc::new(frame(material, -1.25, [150, 80, 30, 180]))),
            1,
        );
        let gone = render(
            Some(Arc::new(frame(material, -1.75, [150, 80, 30, 180]))),
            1,
        );
        let x = match material {
            Material::CellGrid { .. } => 8,
            Material::EdgeGlow { .. } => 40,
            _ => unreachable!(),
        };
        let front_pixel = at(&front, x, 32);
        let partial_pixel = at(&partial, x, 32);
        let gone_pixel = at(&gone, x, 32);
        let blank_pixel = at(&blank, x, 32);
        assert_eq!(gone_pixel, blank_pixel);
        let uv = [(x as f32 + 0.5) / 64.0, 32.5 / 64.0];
        let (alpha, line, half_white) = match material {
            Material::CellGrid {
                glow_opacity,
                glow_falloff,
                glow_feather,
                ..
            } => {
                let world_x = -1.0 + uv[0] * 2.0;
                let line = stripe(world_x + 0.23, 0.03125, 0.01 / 0.5, 2.0);
                let glow_alpha = glow(uv, glow_opacity, glow_falloff, glow_feather);
                (
                    180.0 / 255.0 * 4.0 * (glow_alpha * (1.0 - line) + line),
                    line,
                    0.0,
                )
            }
            Material::EdgeGlow {
                glow_opacity,
                line_thickness,
                ..
            } => (
                180.0 / 255.0 * glow_opacity * (uv[0] / (1.0 - line_thickness)).powi(3),
                0.0,
                0.5,
            ),
            _ => unreachable!(),
        };
        let fade = depth_fade(-1.25, 0.5);
        for channel in 0..3 {
            let color = srgb_to_linear([150, 80, 30][channel]);
            let source =
                linear_to_srgb(color * (1.0 - line * half_white) + line * half_white) * 255.0;
            close(
                front_pixel[channel],
                blend_channel(source.round() as u8, alpha.clamp(0.0, 1.0), 0),
                "unfaded foreground",
            );
            close(
                partial_pixel[channel],
                blend_channel(source.round() as u8, (alpha * fade).clamp(0.0, 1.0), 0),
                "partial depth fade",
            );
        }
        assert_ne!(front_pixel, blank_pixel);
        assert_ne!(partial_pixel, blank_pixel);
    }
}

fn horizontal_line(z: f32, depth_tested: bool) -> WorldProceduralFrame {
    let mut result = WorldProceduralFrame::default();
    let vertices = [
        vertex(-1.0, 0.015625, z, [0.0; 2], [255, 0, 0, 255]),
        vertex(1.0, 0.015625, z, [0.0; 2], [255, 0, 0, 255]),
    ];
    result.submit_lines(&vertices, depth_tested).unwrap();
    result
}

#[test]
fn line_depth_mode_controls_occlusion() {
    let hidden = render(Some(Arc::new(horizontal_line(-1.25, true))), 1);
    let ignored = render(Some(Arc::new(horizontal_line(-1.25, false))), 1);
    let front = render(Some(Arc::new(horizontal_line(-0.8, true))), 1);
    let visible_rows =
        |image: &[[u8; 4]]| (30..=33).any(|y| (10..54).any(|x| at(image, x, y)[0] > 200));
    assert!(
        !visible_rows(&hidden),
        "depth-tested line behind opaque depth"
    );
    assert!(
        visible_rows(&ignored),
        "depth-ignoring line remains visible"
    );
    assert!(
        visible_rows(&front),
        "depth-tested foreground line is visible"
    );
}

#[test]
fn four_sample_grid_and_depth_fade_render() {
    let grid = Material::CellGrid {
        fade_distance_m: 0.5,
        glow_opacity: 0.2,
        glow_falloff: 4.0,
        glow_feather: 2.0,
        line_thickness_m: 0.04,
        spacing_m: 0.5,
        line_offset_m: 0.015625,
    };
    let grid_image = render(Some(Arc::new(frame(grid, -0.8, [255, 255, 255, 64]))), 4);
    let one_sample_grid = render(Some(Arc::new(frame(grid, -0.8, [255, 255, 255, 64]))), 1);
    for (x, y) in [(31, 20), (28, 20)] {
        assert_eq!(
            at(&grid_image, x, y),
            at(&one_sample_grid, x, y),
            "flat grid sample ({x},{y})"
        );
    }
    let ring = Material::EdgeGlow {
        fade_distance_m: 0.5,
        glow_opacity: 0.6,
        line_thickness: 0.1,
        line_opacity: 0.7,
    };
    let ring_image = render(Some(Arc::new(frame(ring, -1.25, [200, 80, 20, 180]))), 4);
    let ring_one_sample = render(Some(Arc::new(frame(ring, -1.25, [200, 80, 20, 180]))), 1);
    for channel in 0..3 {
        close(
            at(&ring_image, 40, 32)[channel],
            f32::from(at(&ring_one_sample, 40, 32)[channel]),
            "four-sample half-faded ring",
        );
    }
    let hidden = render(Some(Arc::new(frame(ring, -1.75, [200, 80, 20, 180]))), 4);
    assert_eq!(hidden, render(None, 4), "fully hidden procedural surface");
    for (z, depth_tested, visible) in [
        (-1.25, true, false),
        (-1.25, false, true),
        (-0.8, true, true),
    ] {
        let line = render(Some(Arc::new(horizontal_line(z, depth_tested))), 4);
        let pixel = at(&line, 32, 31);
        assert_eq!(
            pixel[0] > 200,
            visible,
            "line z={z}, depth_tested={depth_tested}: {pixel:?}"
        );
    }
}

fn blend_pixel(background: [f32; 3], color: [u8; 3], alpha: f32) -> [f32; 3] {
    std::array::from_fn(|index| {
        let source = srgb_to_linear(color[index]);
        source * alpha + background[index] * (1.0 - alpha)
    })
}

fn encoded(pixel: [f32; 3]) -> [u8; 3] {
    pixel.map(|channel| (linear_to_srgb(channel) * 255.0).round() as u8)
}

#[test]
fn grid_line_ring_and_soft_triangle_blend_in_insertion_order() {
    let grid_material = Material::CellGrid {
        fade_distance_m: 1.0,
        glow_opacity: 0.2,
        glow_falloff: 4.0,
        glow_feather: 2.0,
        line_thickness_m: 0.001,
        spacing_m: 1.0,
        line_offset_m: 0.3,
    };
    let ring_material = Material::EdgeGlow {
        fade_distance_m: 1.0,
        glow_opacity: 0.5,
        line_thickness: 0.1,
        line_opacity: 0.4,
    };
    let grid_color = [220, 40, 20, 100];
    let line_color = [20, 220, 40, 128];
    let ring_color = [30, 60, 230, 140];
    let soft_color = [210, 190, 30, 90];
    let mut frame = WorldProceduralFrame::default();
    frame
        .submit(&plane(-0.8, grid_color, [0.0; 2], [1.0; 2]), grid_material)
        .unwrap();
    frame
        .submit_lines(
            &[
                vertex(-1.0, 0.015625, -0.8, [0.0; 2], line_color),
                vertex(1.0, 0.015625, -0.8, [0.0; 2], line_color),
            ],
            true,
        )
        .unwrap();
    frame
        .submit(&plane(-0.8, ring_color, [0.0; 2], [1.0; 2]), ring_material)
        .unwrap();
    frame
        .submit(
            &plane(-0.8, soft_color, [0.0; 2], [1.0; 2]),
            Material::AlphaSoftOcclusion {
                fade_distance_m: 0.5,
            },
        )
        .unwrap();
    let image = render(Some(Arc::new(frame)), 1);
    let mut expected = [0.0; 3];
    let grid_alpha = 100.0 / 255.0 * 4.0 * glow([32.5 / 64.0, 31.5 / 64.0], 0.2, 4.0, 2.0);
    expected = blend_pixel(expected, grid_color[..3].try_into().unwrap(), grid_alpha);
    expected = blend_pixel(expected, line_color[..3].try_into().unwrap(), 128.0 / 255.0);
    let u = 32.5f32 / 64.0;
    let ring_alpha = 140.0 / 255.0 * 0.5 * (u / 0.9).powi(3);
    expected = blend_pixel(expected, ring_color[..3].try_into().unwrap(), ring_alpha);
    expected = blend_pixel(expected, soft_color[..3].try_into().unwrap(), 90.0 / 255.0);
    let pixel = at(&image, 32, 31);
    for channel in 0..3 {
        close(
            pixel[channel],
            f32::from(encoded(expected)[channel]),
            "insertion-order blend",
        );
    }
    let mut swapped_frame = WorldProceduralFrame::default();
    swapped_frame
        .submit(&plane(-0.8, grid_color, [0.0; 2], [1.0; 2]), grid_material)
        .unwrap();
    swapped_frame
        .submit(&plane(-0.8, ring_color, [0.0; 2], [1.0; 2]), ring_material)
        .unwrap();
    swapped_frame
        .submit_lines(
            &[
                vertex(-1.0, 0.015625, -0.8, [0.0; 2], line_color),
                vertex(1.0, 0.015625, -0.8, [0.0; 2], line_color),
            ],
            true,
        )
        .unwrap();
    swapped_frame
        .submit(
            &plane(-0.8, soft_color, [0.0; 2], [1.0; 2]),
            Material::AlphaSoftOcclusion {
                fade_distance_m: 0.5,
            },
        )
        .unwrap();
    let swapped_pixel = at(&render(Some(Arc::new(swapped_frame)), 1), 32, 31);
    let mut swapped = [0.0; 3];
    swapped = blend_pixel(swapped, grid_color[..3].try_into().unwrap(), grid_alpha);
    swapped = blend_pixel(swapped, ring_color[..3].try_into().unwrap(), ring_alpha);
    swapped = blend_pixel(swapped, line_color[..3].try_into().unwrap(), 128.0 / 255.0);
    swapped = blend_pixel(swapped, soft_color[..3].try_into().unwrap(), 90.0 / 255.0);
    for channel in 0..3 {
        close(
            swapped_pixel[channel],
            f32::from(encoded(swapped)[channel]),
            "swapped-order blend",
        );
    }
}
