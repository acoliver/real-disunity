use super::*;
use worldrunner_world_simulation::ui::UiExtraUv;

/// The six components a canvas mesh carries beyond `u` and `v`, in the order `UiExtraUv::to_array`
/// has them, and the corners (bottom left, bottom right, top right, top left) at which each one is
/// 1. The others are 0.
const HIGH_AT: [&[usize]; 6] = [&[0], &[1], &[2], &[3], &[0, 1], &[2, 3]];

/// The draw of a full-screen quad whose corner `c` carries the component values `HIGH_AT` gives.
fn texcoord_quad(material: UiMaterial) -> UiDraw {
    let mut draw = quad(Some(material), None, [0., 0., 8., 8.]);
    draw.extra_uv = std::array::from_fn(|corner| {
        UiExtraUv::from_array(std::array::from_fn(|component| {
            f32::from(u8::from(HIGH_AT[component].contains(&corner)))
        }))
    });
    draw
}

/// The atlas texel at the middle of the run's corner `corner`: the pixel nearest that corner.
fn corner_texel(atlas: &Atlas, corner: usize) -> [u8; 4] {
    let last = SIDE - 1;
    let [column, row] = [[0, 0], [last, 0], [last, last], [0, last]][corner];
    atlas.at(column, row)
}

/// Draws the quad of `texcoord_quad` with the shader of `file` and checks the three components
/// it writes, `first..first + 3` of `HIGH_AT`, at every corner: a texel near a corner is near that
/// corner's value, so a component is high where it is 1 and low where it is 0.
fn check_texcoords(file: &str, first: usize) {
    let mut world = world();
    let program = super::super::material(&mut world, file, [1.0; 4], [0.0; 4]);
    let (plan, layers) = plan(vec![texcoord_quad(material(&world, program))]);
    let atlas = draw(&mut world, &plan, &layers, &stored([]));
    assert!(
        atlas.outcome.report.failures.is_empty(),
        "{:?}",
        atlas.outcome.report.failures
    );
    for corner in 0..4 {
        let texel = corner_texel(&atlas, corner);
        for channel in 0..3 {
            let high = HIGH_AT[first + channel].contains(&corner);
            let value = texel[channel];
            assert!(
                if high { value > 200 } else { value < 100 },
                "{file} component {} at corner {corner} is {value}, expected {}",
                first + channel,
                if high { "high" } else { "low" }
            );
        }
    }
}

fn assert_screen_ui_draw(
    frame: &UiFrame,
    layers: &UiLayers,
    adapted: &super::super::super::frame::Adapted,
) {
    let draw = adapted
        .frame
        .records
        .iter()
        .find_map(|record| match record {
            Record::Draws(draw) => Some(draw),
            _ => None,
        })
        .expect("the game-material UI run is drawn");

    assert_eq!(frame.atlas_size(), [8, 8]);
    assert_eq!(
        draw.target.colors[0].texture,
        ids::render_texture(
            worldrunner_world_simulation::graphics::RenderTextureId::from_bits(
                (1 << 32) | 0xFFFF_FFFE
            )
        )
    );
    assert_eq!(layers.runs[0].atlas, [0, 0, 5, 4]);
    assert_eq!(
        draw.values.values.get("_ScreenParams"),
        Some(&PropertyValue::Vector([
            1280.0,
            720.0,
            1.0 + 1.0 / 1280.0,
            1.0 + 1.0 / 720.0,
        ])),
        "the shader's screen globals describe the display, not the atlas"
    );
    assert!(
        draw.values.values.get("_ProjectionParams").is_none(),
        "screen-space UI draws have no inherited camera projection parameters"
    );
    let renderer = &adapted.frame.renderers[&draw.draws[0].renderer];
    assert_eq!(
        renderer.per_draw.values.get("unity_ObjectToWorld"),
        Some(&PropertyValue::Matrix(Mat4::IDENTITY.to_cols_array()))
    );
    let PropertyValue::Matrix(view) = draw.values.values.get("unity_MatrixV").unwrap() else {
        panic!("UI view matrix is not a matrix");
    };
    assert_eq!(
        view.map(f32::to_bits),
        Mat4::IDENTITY.to_cols_array().map(f32::to_bits)
    );
    let PropertyValue::Matrix(view_projection) = draw.values.values.get("unity_MatrixVP").unwrap()
    else {
        panic!("UI view-projection matrix is not a matrix");
    };
    let width = 1280.0_f32;
    let height = 720.0_f32;
    let x_pixels_per_canvas_pixel = view_projection[0].abs() * width * 0.5;
    let y_pixels_per_canvas_pixel = view_projection[5].abs() * height * 0.5;
    assert_eq!(x_pixels_per_canvas_pixel.to_bits(), 1.0_f32.to_bits());
    assert_eq!(y_pixels_per_canvas_pixel.to_bits(), 1.0_f32.to_bits());
}

#[test]
fn a_game_material_ui_draw_uses_screen_globals_and_screen_pixel_projection() {
    let mut world = world();
    let red = flat(&mut world, [1.0, 0.0, 0.0, 1.0]);
    let (plan, layers) = plan(vec![quad(
        Some(material(&world, red)),
        None,
        [2., 3., 5., 4.],
    )]);
    let frame = UiFrame::new(&plan, &layers, [1280, 720]).unwrap();
    world
        .set_global_property(
            worldrunner_world_simulation::graphics::PropertyValue::Vector(
                "_ProjectionParams".to_owned(),
                [1.0, 0.3, 1000.0, 0.001],
            ),
        )
        .unwrap();
    let mut snapshot = snapshot(&mut world);
    snapshot.include_materials(&world, [red]);
    let mut available = available(&snapshot, 1, &[]);
    let mesh = 1_u64 << 62;
    available.meshes.insert(mesh);
    available.sub_meshes.insert(mesh, vec![6]);
    let adapted = adapt_snapshot(
        FrameWork {
            snapshot: &snapshot,
            ui: Some(&frame),
            batch: crate::offscreen::UiBatch::Whole,
        },
        &available,
        &Settings {
            screen: Some([1280, 720]),
            ..Settings::default()
        },
        false,
        None,
    );
    assert_screen_ui_draw(&frame, &layers, &adapted);
}

#[test]
fn a_draw_gives_the_first_set_its_third_and_fourth_components_and_the_second_set_per_corner() {
    check_texcoords("texcoords_first", 0);
}

#[test]
fn a_draw_gives_the_second_set_all_four_components_per_corner() {
    check_texcoords("texcoords_second", 3);
}
