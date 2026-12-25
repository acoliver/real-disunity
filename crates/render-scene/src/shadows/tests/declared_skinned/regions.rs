use super::super::*;

pub(super) type Region = (usize, usize, usize, usize);

/// An upright pixel rectangle inside the middle band (y = -0.2 to 0.2 m) of a quad at z = 1 m that
/// spans `left` to `right` in millimetres, less two pixels on each side. Perspective slants the
/// quad's sides, so its bounding box would reach into its neighbours.
pub(super) fn quad(view: &SceneView, [left, right]: [i64; 2]) -> Region {
    let viewport = view.viewport();
    let size = [viewport.width, viewport.height]
        .map(|side| f32::from(u16::try_from(side).expect("test viewport fits u16")));
    let project = |x: i64, y: i64| {
        let world = glam::Vec3::from([x, y, 1_000].map(crate::geometry::millimeter_to_meter));
        let clip = view.view_projection_matrix().project_point3(world);
        [
            (clip.x * 0.5 + 0.5) * size[0],
            (0.5 - clip.y * 0.5) * size[1],
        ]
    };
    let [low_left, high_left] = [project(left, -200), project(left, 200)];
    let [low_right, high_right] = [project(right, -200), project(right, 200)];
    let region = (
        pixel(low_left[0].max(high_left[0]).ceil()) + 2,
        pixel(low_right[0].min(high_right[0]).floor()) - 2,
        pixel(high_left[1].max(high_right[1]).ceil()) + 2,
        pixel(low_left[1].min(low_right[1]).floor()) - 2,
    );
    assert!(
        region.0 < region.1 && region.2 < region.3,
        "a projected quad keeps some pixels: {region:?}"
    );
    region
}

fn pixel(value: f32) -> usize {
    value
        .to_string()
        .parse()
        .expect("projected pixel coordinate is nonnegative and finite")
}

pub(super) fn count(pixels: &[[u8; 4]], width: usize, region: Region) -> usize {
    let (left, right, top, bottom) = region;
    pixels
        .iter()
        .enumerate()
        .filter(|(index, pixel)| {
            let x = index % width;
            let y = index / width;
            x >= left && x < right && y >= top && y < bottom && **pixel != [0; 4]
        })
        .count()
}

pub(super) fn same_region(a: &[[u8; 4]], b: &[[u8; 4]], width: usize, region: Region) -> bool {
    let (left, right, top, bottom) = region;
    (top..bottom).all(|y| (left..right).all(|x| a[y * width + x] == b[y * width + x]))
}
