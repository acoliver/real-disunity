//! Camera canvases: one projection per root canvas, and each root keeps its own.
use super::*;

fn through_camera(f: &mut Fixture, canvas: usize, orthographic_size: f32) {
    let mode = CanvasMode::ScreenSpaceCamera {
        camera: f.camera,
        orthographic_size,
        plane_distance: 2.,
    };
    f.world
        .set_component(
            f.canvases[canvas],
            ComponentDesc::Canvas(Canvas { mode, ..overlay() }),
        )
        .unwrap();
}

#[test]
fn a_camera_canvas_computes_its_projection_once_for_all_its_rects() {
    let mut f = fixture();
    through_camera(&mut f, 0, 5.);
    counts();
    prepare(&mut f.world, &f.fonts, SIZE).unwrap();
    let work = counts();
    equal(&mut f, SIZE);
    assert_eq!(work.get(&(Work::Projection, None)), Some(&1), "{work:?}");
}

#[test]
fn each_root_canvas_keeps_its_own_projection() {
    let mut f = fixture();
    through_camera(&mut f, 0, 5.);
    through_camera(&mut f, 1, 8.);
    equal(&mut f, SIZE);
    let layout = f
        .world
        .ui_layout(SIZE.into(), &UiLayoutRules::default())
        .unwrap();
    let close = |actual: f32, expected: f32| (actual - expected).abs() < 1e-4;
    let sizes = [
        (f.roots[0], Some(5.)),
        (f.branches[0], Some(5.)),
        (f.branches[1], Some(5.)),
        (f.leaf, Some(5.)),
        (f.roots[1], Some(8.)),
        (f.roots[2], None),
    ];
    for (object, size) in sizes {
        let rect = layout
            .rects
            .iter()
            .find(|rect| rect.object == object)
            .unwrap();
        let scale = rect.pixels_from_world.unwrap().y_axis.y;
        let unit = rect.canvas_camera.map(|camera| camera.world_per_pixel);
        if let Some(size) = size {
            assert!(close(scale, 480. / (2. * size)), "{object:?}: {scale}");
            assert!(close(unit.unwrap(), 2. * size / 480.), "{object:?}");
        } else {
            assert!(close(scale, 1.), "{object:?}: {scale}");
            assert!(unit.is_none(), "{object:?}");
        }
    }
}
