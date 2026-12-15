use super::*;
use worldrunner_render_post::{AntiAliasing, MsaaSamples, PostResolve};

const OUTLINE_PIXELS: f64 = 3.0;

fn outline_styles() -> SceneContours {
    let mut styles = vec![None; 256];
    styles[255] = Some(SceneContourStyle {
        size_micro: 3_000_000,
        color_micro: [0, 0, 1_000_000, 1_000_000],
        ..Default::default()
    });
    SceneContours::new(SIZE, styles).unwrap()
}

fn outlined_source(shape: Shape) -> RenderScene {
    let source = source(255, shape, false);
    let effects = source
        .effects()
        .unwrap()
        .clone()
        .with_contours(outline_styles())
        .unwrap();
    source
        .with_objects_and_effects(source.geometry().objects().to_vec(), Some(effects))
        .unwrap()
}

/// Distance in pixels from every pixel to the nearest visible member pixel, `INFINITY` when the
/// frame has none.
fn distances(mask: &[u8]) -> Vec<f64> {
    let width = SIZE[0] as usize;
    // Pixel coordinates of a small test frame: both fit in u32 and convert to f64 exactly.
    let at = |index: usize| {
        let coordinate = |value: usize| f64::from(u32::try_from(value).expect("test frame pixel"));
        (coordinate(index % width), coordinate(index / width))
    };
    let seeds: Vec<(f64, f64)> = mask
        .iter()
        .enumerate()
        .filter(|(_, id)| **id == 255)
        .map(|(index, _)| at(index))
        .collect();
    (0..mask.len())
        .map(|index| {
            let (x, y) = at(index);
            seeds
                .iter()
                .map(|(sx, sy)| (sx - x).hypot(sy - y))
                .fold(f64::INFINITY, f64::min)
        })
        .collect()
}

#[test]
fn gpu_contour_composite_outlines_visible_members_and_leaves_the_rest_unchanged() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = context();
    for shape in [Shape::Quad, Shape::Occluded, Shape::Hidden] {
        let mut rig = Rig::new(&context, &outlined_source(shape), 1);
        rig.frame.unlit = true;
        let outlined = rig.draw(&context);
        let mask = outlined.mask.clone().expect("a member allocates IDs");
        let handle = rig.gpu.instance_handles().next().unwrap();
        let object = rig.gpu.instance(handle).unwrap().0;
        rig.gpu
            .set_instance_object(handle, object.with_contour_id(0))
            .unwrap();
        let plain = rig.draw(&context);
        assert!(plain.mask.is_none());
        let mut outlined_pixels = 0;
        for (index, distance) in distances(&mask).into_iter().enumerate() {
            let actual = &outlined.color[index * 4..index * 4 + 3];
            let expected = &plain.color[index * 4..index * 4 + 3];
            if distance == 0.0 || distance >= OUTLINE_PIXELS + 0.5 {
                assert_eq!(actual, expected, "pixel {index} outside the outline");
            } else if distance <= OUTLINE_PIXELS - 0.5 {
                assert_eq!(actual, [0, 0, 255], "pixel {index} inside the outline");
                outlined_pixels += 1;
            }
        }
        if matches!(shape, Shape::Hidden) {
            assert!(!mask.contains(&255));
            assert_eq!(outlined.color, plain.color);
        } else {
            assert!(outlined_pixels > 0, "{outlined_pixels} pixels outlined");
        }
    }
}

fn temporal_rig(context: &GpuContext, id: u8) -> Rig {
    let source = source(id, Shape::Quad, false);
    let mut parts = effect_parts();
    parts.anti_alias = SceneAntiAlias::taa(900_000);
    let effects = SceneEffects::new(parts)
        .unwrap()
        .with_contours(source.effects().unwrap().contours().clone())
        .unwrap();
    let source = source
        .with_objects_and_effects(source.geometry().objects().to_vec(), Some(effects))
        .unwrap();
    let mut rig = Rig::new(context, &source, 1);
    rig.gpu.set_contours(outline_styles()).unwrap();
    rig.renderer = FrameRenderer::hdr_antialiased(
        context,
        SIZE,
        COLOR_FORMAT,
        AntiAliasing::new(MsaaSamples::X1, PostResolve::None),
        ToneMap::Reinhard,
        source.effects(),
    )
    .unwrap();
    rig
}

#[test]
#[ignore = "measurement probe: print raw motion-plus-jitter variance on the target GPU"]
fn gpu_contour_moving_camera_taa_shimmer_probe() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = context();
    let mut outlined = temporal_rig(&context, 255);
    let mut plain = temporal_rig(&context, 0);
    let mut sum = vec![0.0_f64; 32 * 24];
    let mut squares = vec![0.0_f64; 32 * 24];
    let frames = 16_u16;
    let mut produced_contour = false;
    for index in 0..frames {
        // A static object with a camera translating 0.05 raster pixels per frame.
        let translation = -2.0 * f32::from(index) * 0.05 / 32.0;
        for rig in [&mut outlined, &mut plain] {
            rig.frame.view_projection.w_axis.x = translation;
            rig.renderer
                .set_frame_time(std::time::Duration::from_secs_f32(f32::from(index) / 60.0));
        }
        let selected = outlined.draw(&context);
        let baseline = plain.draw(&context);
        for (pixel, (a, b)) in selected
            .color
            .chunks_exact(4)
            .zip(baseline.color.chunks_exact(4))
            .enumerate()
        {
            let outline = (f64::from(a[2]) - f64::from(b[2])) / 255.0;
            produced_contour |= a[2] != b[2];
            sum[pixel] += outline;
            squares[pixel] += outline * outline;
        }
    }
    let variance: Vec<_> = sum
        .iter()
        .zip(&squares)
        .map(|(sum, squares)| {
            (squares / f64::from(frames) - (sum / f64::from(frames)).powi(2)).max(0.0)
        })
        .collect();
    let edge: Vec<_> = (0..24_usize)
        .flat_map(|y| (0..32_usize).map(move |x| (x, y)))
        .filter(|&(x, y)| {
            (4..28).contains(&x)
                && (2..22).contains(&y)
                && (!(9..23).contains(&x) || !(7..17).contains(&y))
        })
        .map(|(x, y)| variance[y * 32 + x])
        .collect();
    let count = f64::from(u32::try_from(edge.len()).unwrap());
    let mean = edge.iter().sum::<f64>() / count;
    let maximum = edge.into_iter().fold(0.0_f64, f64::max);
    println!(
        "contour raw motion-plus-jitter contribution variance: frames={frames} mean={mean:.9} max={maximum:.9} per_pixel={variance:?}"
    );
    assert!(
        produced_contour,
        "the outlined capture must contain a contour"
    );
    assert!(mean.is_finite() && maximum.is_finite() && variance.iter().all(|v| v.is_finite()));
}
