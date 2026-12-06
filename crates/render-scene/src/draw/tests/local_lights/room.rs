use super::*;

fn grey_panel(center: [i64; 3], basis: [[i64; 3]; 3], grey: u32) -> SceneObject {
    placement(SceneTransform::from_basis(center, basis))
        .with_tint(SceneTint::new([grey; 3]).unwrap())
}

fn room() -> RenderScene {
    let floor = grey_panel(
        [0, 0, 0],
        [[3_000_000, 0, 0], [0, 2_800_000, 0], [0, 0, 1_000_000]],
        460_000,
    );
    let back = grey_panel(
        [0, 2800, 1500],
        [[3_000_000, 0, 0], [0, 0, 1_500_000], [0, -1_000_000, 0]],
        580_000,
    );
    let left = grey_panel(
        [-3000, 0, 1500],
        [[0, -2_800_000, 0], [0, 0, -1_500_000], [1_000_000, 0, 0]],
        560_000,
    );
    let right = grey_panel(
        [3000, 0, 1500],
        [[0, 2_800_000, 0], [0, 0, -1_500_000], [-1_000_000, 0, 0]],
        500_000,
    );
    let point = SceneLocalLightParts {
        position_millimeters: [-1700, 1200, 1050],
        intensity_micro: 9_000_000,
        range_millimeters: 4400,
        decay_micro: 2_000_000,
        ..local([1_000_000, 0, 0])
    };
    let spot = SceneLocalLightParts {
        kind: SceneLocalLightKind::Spot(
            SceneSpotCone::new(
                SceneDirection::new([0, 447_214, -894_427]).unwrap(),
                17_000,
                32_000,
                1_400_000,
            )
            .unwrap(),
        ),
        position_millimeters: [1450, -650, 2550],
        intensity_micro: 19_000_000,
        range_millimeters: 5700,
        decay_micro: 2_000_000,
        ..local([1_000_000; 3])
    };
    dark_scene(
        SceneAlphaMode::Opaque,
        vec![floor, back, left, right],
        light_set([point, spot]),
    )
}

#[test]
fn room_capture_shows_red_and_white_light() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = context();
    let view = SceneView::new(
        CameraPose {
            eye_millimeters: [0, -6300, 2650],
            target_millimeters: [0, 550, 950],
        },
        camera(),
        Viewport {
            width: 768,
            height: 512,
        },
    )
    .unwrap();
    let image = capture_scene(&context, &room(), &view).unwrap();
    let colors = image.pixels.as_chunks::<4>().0;
    assert!(
        colors
            .iter()
            .filter(|p| p[0] > 125 && p[1] < 30 && p[2] < 30)
            .count()
            > 1000
    );
    assert!(
        colors
            .iter()
            .filter(|p| p[0].abs_diff(p[1]) < 10 && p[1] > 125 && p[2] > 125)
            .count()
            > 1000
    );
    if let Some(path) = std::env::var_os("RD_LOCAL_LIGHT_ROOM_PNG") {
        let mut encoder = png::Encoder::new(
            std::io::BufWriter::new(std::fs::File::create(path).unwrap()),
            image.viewport.width,
            image.viewport.height,
        );
        encoder.set_color(png::ColorType::Rgba);
        encoder.set_depth(png::BitDepth::Eight);
        encoder
            .write_header()
            .unwrap()
            .write_image_data(&image.pixels)
            .unwrap();
    }
}
