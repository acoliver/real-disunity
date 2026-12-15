//! Synthetic integer-mask fixtures. These tests need a GPU; CPU equations live separately.
use worldrunner_render_plan::{SceneContourFill, SceneContourStyle, SceneContours};
mod coverage;
mod support;
use support::*;

#[test]
fn gpu_contour_exact_disk_ring_around_quad() {
    let (device, queue) = crate::gpu_tests::gpu();
    let mut rig = Rig::new(&device, &queue, [32, 24], [32, 24], 1);
    let table = table(SceneContourStyle {
        size_micro: 3_000_000,
        color_micro: [1_000_000, 0, 0, 1_000_000],
        ..Default::default()
    });
    rig.activate(&device, &table);
    let pixels = rig.draw(&device, &queue, 0, [0.0; 2]);
    for y in 0..24_i32 {
        for x in 0..32_i32 {
            let inside = (8..24).contains(&x) && (6..18).contains(&y);
            let dx = f64::from(x - x.clamp(8, 23));
            let dy = f64::from(y - y.clamp(6, 17));
            let distance = dx.hypot(dy);
            let coverage = if inside || distance > 3.0 {
                0.0
            } else {
                super::reference::coverage(distance, 3.0)
            };
            let pixel = pixel(&pixels, 32, x, y);
            assert_eq!(pixel[0] != 0, coverage > 0.0, "ring membership {x},{y}");
            assert!(
                (f64::from(pixel[0]) - coverage * 255.0).abs() <= 1.0,
                "edge coverage {x},{y}"
            );
            assert_eq!(&pixel[1..], &[0, 0, 255]);
        }
    }
}

#[test]
fn gpu_contour_fill_on_off_and_fixed_animation_pulse() {
    let (device, queue) = crate::gpu_tests::gpu();
    let mut rig = Rig::new(&device, &queue, [32, 24], [32, 24], 1);
    let mut style = SceneContourStyle {
        size_micro: 0,
        fill: Some(SceneContourFill {
            filler_color_micro: [0, 1_000_000, 0, 1_000_000],
            effect_strength_micro: 1_000_000,
            ..Default::default()
        }),
        ..Default::default()
    };
    rig.activate(&device, &table(style));
    assert_eq!(
        pixel(&rig.draw(&device, &queue, 0, [0.0; 2]), 32, 16, 12),
        [0, 255, 0, 255]
    );
    style.fill = None;
    rig.activate(&device, &table(style));
    assert_eq!(
        pixel(&rig.draw(&device, &queue, 0, [0.0; 2]), 32, 16, 12),
        [0, 0, 0, 255]
    );
    style.size_micro = 3_000_000;
    style.color_micro = [1_000_000, 0, 0, 1_000_000];
    style.pulse_period_milliseconds = 1000;
    style.pulse_power_micro = 2_000_000;
    rig.activate(&device, &table(style));
    assert_eq!(
        pixel(&rig.draw(&device, &queue, 0, [0.0; 2]), 32, 7, 12),
        [0, 0, 0, 255]
    );
    assert_eq!(
        pixel(&rig.draw(&device, &queue, 500, [0.0; 2]), 32, 7, 12),
        [255, 0, 0, 255]
    );
}

#[test]
fn gpu_contour_touching_ids_keep_distinct_fill_styles() {
    let (device, queue) = crate::gpu_tests::gpu();
    let mut rig = Rig::new(&device, &queue, [32, 24], [32, 24], 1);
    rig.write_ids(&device, &queue, true);
    let fill = |color| SceneContourStyle {
        size_micro: 3_000_000,
        color_micro: color,
        fill: Some(SceneContourFill {
            filler_color_micro: color,
            effect_strength_micro: 1_000_000,
            ..Default::default()
        }),
        ..Default::default()
    };
    let mut styles = vec![None; 256];
    styles[1] = Some(fill([1_000_000, 0, 0, 1_000_000]));
    styles[2] = Some(fill([0, 0, 1_000_000, 1_000_000]));
    rig.activate(&device, &SceneContours::new([32, 24], styles).unwrap());
    let pixels = rig.draw(&device, &queue, 0, [0.0; 2]);
    assert_eq!(pixel(&pixels, 32, 15, 12), [255, 0, 0, 255]);
    assert_eq!(pixel(&pixels, 32, 16, 12), [0, 0, 255, 255]);
    assert_eq!(pixel(&pixels, 32, 15, 5), [255, 0, 0, 255]);
    assert_eq!(pixel(&pixels, 32, 16, 5), [0, 0, 255, 255]);
}

#[test]
fn gpu_contour_msaa_half_covered_edge_uses_majority_including_zero() {
    let (device, queue) = crate::gpu_tests::gpu();
    let mut rig = Rig::new(&device, &queue, [32, 24], [32, 24], 4);
    let style = SceneContourStyle {
        size_micro: 0,
        fill: Some(SceneContourFill {
            filler_color_micro: [0, 1_000_000, 0, 1_000_000],
            effect_strength_micro: 1_000_000,
            ..Default::default()
        }),
        ..Default::default()
    };
    rig.activate(&device, &table(style));
    let pixels = rig.draw(&device, &queue, 0, [0.0; 2]);
    assert_eq!(
        pixel(&pixels, 32, 8, 12),
        [0, 0, 0, 255],
        "two covered lanes tie with zero"
    );
    assert_eq!(
        pixel(&pixels, 32, 9, 12),
        [0, 255, 0, 255],
        "all four covered lanes"
    );
}

#[test]
fn gpu_contour_reduced_mask_maps_nearest_to_output_grid() {
    let (device, queue) = crate::gpu_tests::gpu();
    let mut rig = Rig::new(&device, &queue, [16, 12], [32, 24], 1);
    rig.activate(
        &device,
        &table(SceneContourStyle {
            size_micro: 3_000_000,
            color_micro: [1_000_000, 0, 0, 1_000_000],
            ..Default::default()
        }),
    );
    let pixels = rig.draw(&device, &queue, 0, [0.0; 2]);
    assert_eq!(pixel(&pixels, 32, 7, 12), [255, 0, 0, 255]);
    assert_eq!(pixel(&pixels, 32, 8, 12), [0, 0, 0, 255]);
    let boundary = pixel(&pixels, 32, 5, 12);
    assert!((f64::from(boundary[0]) - 127.5).abs() <= 1.0);
    assert_eq!(&boundary[1..], &[0, 0, 255]);
    assert_eq!(pixel(&pixels, 32, 4, 12), [0, 0, 0, 255]);
}

#[test]
fn gpu_contour_no_members_and_active_to_empty_are_byte_identical() {
    let (device, queue) = crate::gpu_tests::gpu();
    let mut rig = Rig::new(&device, &queue, [32, 24], [32, 24], 1);
    rig.source_pattern = true;
    let baseline = rig.draw(&device, &queue, 0, [0.0; 2]);
    assert_ne!(pixel(&baseline, 32, 8, 6), pixel(&baseline, 32, 23, 17));
    assert!(baseline.chunks_exact(4).any(|p| p[3] != 255));
    assert!(rig.chain.contour_composite().is_none());
    rig.activate(
        &device,
        &table(SceneContourStyle {
            size_micro: 3_000_000,
            ..Default::default()
        }),
    );
    assert_ne!(baseline, rig.draw(&device, &queue, 0, [0.0; 2]));
    let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
    {
        let view = rig.ids.create_view(&wgpu::TextureViewDescriptor::default());
        let _pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: &view,
                depth_slice: None,
                resolve_target: None,
                ops: wgpu::Operations {
                    load: wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT),
                    store: wgpu::StoreOp::Store,
                },
            })],
            ..Default::default()
        });
    }
    queue.submit([encoder.finish()]);
    assert_eq!(
        baseline,
        rig.draw(&device, &queue, 0, [0.0; 2]),
        "all-zero mask also preserves bytes"
    );
    rig.chain
        .set_contours(&device, None, &SceneContours::default())
        .unwrap();
    assert!(rig.chain.contour_composite().is_none());
    assert_eq!(baseline, rig.draw(&device, &queue, 0, [0.0; 2]));
}
