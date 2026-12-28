use crate::light_clusters::{ClusterGrid, LightClusters, LightClustersError, cluster_local_lights};
use crate::view::{CameraPose, OrthographicLens, SceneView, Viewport};
use worldrunner_render_plan::{
    SceneCamera, SceneLocalLight, SceneLocalLightKind, SceneLocalLightParts, SceneLocalLights,
    SceneTint,
};

fn camera(near: u32, far: u32) -> SceneCamera {
    SceneCamera {
        vertical_fov_millidegrees: 90_000,
        near_plane_millimeters: near,
        far_plane_millimeters: far,
    }
}

fn view(near: u32, far: u32, eye: [i64; 3], target: [i64; 3]) -> SceneView {
    SceneView::new(
        CameraPose {
            eye_millimeters: eye,
            target_millimeters: target,
        },
        camera(near, far),
        Viewport {
            width: 800,
            height: 600,
        },
    )
    .unwrap()
}

fn light(position: [i64; 3], range_mm: u32) -> SceneLocalLight {
    SceneLocalLight::new(SceneLocalLightParts {
        kind: SceneLocalLightKind::Point,
        position_millimeters: position,
        color: SceneTint::new([1_000_000; 3]).unwrap(),
        intensity_micro: 1_000_000,
        range_millimeters: range_mm,
        decay_micro: 1_000_000,
        specular_scale_micro: 1_000_000,
        layer_mask: u32::MAX,
    })
    .unwrap()
}

fn lights(values: impl IntoIterator<Item = SceneLocalLight>) -> SceneLocalLights {
    SceneLocalLights::new(values.into_iter().collect()).unwrap()
}

fn grid() -> ClusterGrid {
    ClusterGrid::new(8, 6, 12).unwrap()
}

fn cluster(output: &LightClusters, x: u32, y: u32, z: u32) -> &[u32] {
    output.light_indices(x, y, z)
}

#[test]
fn small_light_is_localized_in_screen_and_depth() {
    let camera = view(100, 10_000, [0, 0, 0], [0, 1_000, 0]);
    let output =
        cluster_local_lights(&lights([light([0, 5_000, 0], 500)]), &camera, grid()).unwrap();
    assert!(cluster(&output, 4, 3, output.depth_slice(5.0)).contains(&0));
    assert!(cluster(&output, 0, 0, output.depth_slice(5.0)).is_empty());
    assert!(
        (0..grid().depth_slices())
            .filter(|&z| z > output.depth_slice(5.5))
            .all(|z| !(0..8).any(|x| (0..6).any(|y| cluster(&output, x, y, z).contains(&0))))
    );
}

#[test]
fn behind_light_is_rejected_unless_its_sphere_reaches_the_view() {
    let camera = view(100, 10_000, [0, 0, 0], [0, 1_000, 0]);
    let output = cluster_local_lights(
        &lights([light([0, -2_000, 0], 500), light([0, -500, 0], 1_000)]),
        &camera,
        grid(),
    )
    .unwrap();
    assert!(
        (0..12).all(|z| (0..8).all(|x| (0..6).all(|y| !cluster(&output, x, y, z).contains(&0))))
    );
    assert!(
        (0..12).any(|z| (0..8).any(|x| (0..6).any(|y| cluster(&output, x, y, z).contains(&1))))
    );
}

#[test]
fn cluster_indices_keep_ascending_light_order() {
    let camera = view(100, 10_000, [0, 0, 0], [0, 1_000, 0]);
    let output = cluster_local_lights(
        &lights([light([0, 5_000, 0], 1_000), light([100, 5_000, 0], 1_000)]),
        &camera,
        grid(),
    )
    .unwrap();
    assert_eq!(cluster(&output, 4, 3, output.depth_slice(5.0)), &[0, 1]);
}

#[test]
fn empty_lights_produce_empty_indices_and_zero_counts() {
    let output = cluster_local_lights(
        &SceneLocalLights::empty(),
        &view(100, 10_000, [0, 0, 0], [0, 1_000, 0]),
        grid(),
    )
    .unwrap();
    assert!(output.indices().is_empty());
    assert!((0..12).all(|z| (0..8).all(|x| (0..6).all(|y| output.cluster_count(x, y, z) == 0))));
}

#[test]
fn logarithmic_slice_terms_include_both_clip_planes_in_f32() {
    for (near, far) in [
        (100, 10_000),
        (100, 1_000_000),
        (1_000, 10_000_000),
        (100, 9_000_000),
    ] {
        let output = cluster_local_lights(
            &SceneLocalLights::empty(),
            &view(near, far, [0, 0, 0], [0, 1_000, 0]),
            ClusterGrid::new(1, 1, 24).unwrap(),
        )
        .unwrap();
        let [scale, bias] = output.depth_terms();
        let [near_depth, far_depth] =
            view(near, far, [0, 0, 0], [0, 1_000, 0]).clip_distances_meters();
        let near_slice = slice_value(near_depth, scale, bias);
        let far_slice = slice_value(far_depth, scale, bias);
        assert_eq!(near_slice, 0, "near={near} far={far}");
        assert!(far_slice < 24, "far={far} maps to {far_slice}");
    }
}

#[test]
fn sampled_sphere_points_inside_frustum_are_covered() {
    let cameras = [
        view(100, 20_000, [0, 0, 0], [0, 1_000, 0]),
        view(100, 20_000, [2_000, -1_000, 500], [-1_000, 2_000, 800]),
    ];
    let grid = ClusterGrid::new(8, 6, 16).unwrap();
    for camera in cameras {
        for (centre, radius_mm) in [
            ([0, 0, 0], 60_000),
            ([1_000, 4_000, 300], 500),
            ([1_500, 7_000, -500], 20_000),
        ] {
            let radius = crate::view::meters_scalar(radius_mm);
            let output =
                cluster_local_lights(&lights([light(centre, radius_mm)]), &camera, grid).unwrap();
            let mut inside = 0;
            for sample in 0..2048_u32 {
                let point = sphere_sample(sample, radius, centre);
                let view_point = camera.view_matrix().transform_point3(point);
                let depth = -view_point.z;
                if depth < camera.clip_distances_meters()[0]
                    || depth > camera.clip_distances_meters()[1]
                {
                    continue;
                }
                let ndc = camera.view_projection_matrix().project_point3(point);
                if ndc.x.abs() >= 1.0 || ndc.y.abs() >= 1.0 {
                    continue;
                }
                inside += 1;
                let px = floor_u32((ndc.x + 1.0) * 400.0);
                let py = floor_u32((1.0 - ndc.y) * 300.0);
                let z = output.depth_slice(depth);
                assert!(
                    cluster(&output, px * 8 / 800, py * 6 / 600, z).contains(&0),
                    "sample {sample} at {point:?}"
                );
            }
            assert!(inside > 0, "no sample of {centre:?} is on screen");
        }
    }
}

fn sphere_sample(index: u32, radius: f32, centre_mm: [i64; 3]) -> glam::Vec3 {
    let sample_index = f32::from(u16::try_from(index).expect("sample count fits u16"));
    let scrambled = f32::from(u16::try_from(index * 1597 % 2048).expect("sample count fits u16"));
    let u = (sample_index + 0.5) / 2048.0;
    let z = 2.0 * (scrambled + 0.5) / 2048.0 - 1.0;
    let angle = sample_index * 2.399_963_1;
    let radial = (1.0 - z * z).sqrt();
    glam::Vec3::from_array(centre_mm.map(crate::geometry::millimeter_to_meter))
        + glam::Vec3::new(radial * angle.cos(), radial * angle.sin(), z) * radius * u.cbrt()
}

#[test]
fn invalid_grids_and_orthographic_views_are_rejected() {
    assert!(matches!(
        ClusterGrid::new(0, 1, 1),
        Err(LightClustersError::InvalidGridSize { .. })
    ));
    assert!(matches!(
        ClusterGrid::new(1, 1, 1_000_000),
        Err(LightClustersError::InvalidGridSize { .. })
    ));
    let ortho = SceneView::orthographic(
        CameraPose {
            eye_millimeters: [0, 0, 0],
            target_millimeters: [0, 1_000, 0],
        },
        OrthographicLens {
            vertical_half_extent_meters: 2.0,
            near_meters: 0.1,
            far_meters: 100.0,
        },
        [0.0, 0.0, 1.0],
        Viewport {
            width: 800,
            height: 600,
        },
    )
    .unwrap();
    assert!(matches!(
        cluster_local_lights(&SceneLocalLights::empty(), &ortho, grid()),
        Err(LightClustersError::UnsupportedProjection)
    ));
}

#[test]
fn inactive_lights_are_skipped_without_renumbering() {
    let mut zero_energy = light([0, 5_000, 0], 2_000).parts();
    zero_energy.intensity_micro = 0;
    let mut black = light([0, 5_000, 0], 2_000).parts();
    black.color = SceneTint::new([0; 3]).unwrap();
    let mut masked = light([0, 5_000, 0], 2_000).parts();
    masked.layer_mask = 0;
    let output = cluster_local_lights(
        &lights([
            SceneLocalLight::new(zero_energy).unwrap(),
            light([0, 5_000, 0], 2_000),
            SceneLocalLight::new(black).unwrap(),
            light([100, 5_000, 0], 2_000),
            SceneLocalLight::new(masked).unwrap(),
        ]),
        &view(100, 10_000, [0, 0, 0], [0, 1_000, 0]),
        grid(),
    )
    .unwrap();
    assert!(cluster(&output, 4, 3, output.depth_slice(5.0)).contains(&1));
    assert!(cluster(&output, 4, 3, output.depth_slice(5.0)).contains(&3));
    assert!(
        !output.indices().contains(&0)
            && !output.indices().contains(&2)
            && !output.indices().contains(&4)
    );
}
fn slice_value(depth: f32, scale: f32, bias: f32) -> u32 {
    floor_u32((depth.log2() * scale + bias).max(0.0))
}

fn floor_u32(value: f32) -> u32 {
    if value >= f32::from(u16::MAX) {
        return u16::MAX.into();
    }
    let value = f64::from(value.floor()).max(0.0);
    let (mut low, mut high) = (0_u16, u16::MAX);
    while low < high {
        let middle = low + (high - low) / 2 + 1;
        if f64::from(middle) <= value {
            low = middle;
        } else {
            high = middle - 1;
        }
    }
    u32::from(low)
}

#[test]
#[should_panic(expected = "is outside")]
fn a_tile_past_the_right_edge_does_not_read_the_next_row() {
    let camera = view(100, 10_000, [0, 0, 0], [0, 1_000, 0]);
    let output = cluster_local_lights(&SceneLocalLights::empty(), &camera, grid()).unwrap();
    output.cluster_range(grid().tiles_across(), 0, 0);
}

#[test]
fn small_lights_on_slice_edges_are_listed_on_both_sides() {
    let camera = view(100, 9_000_000, [0, 0, 0], [0, 1_000, 0]);
    let grid = ClusterGrid::new(20, 10, 24).unwrap();
    let empty = cluster_local_lights(&SceneLocalLights::empty(), &camera, grid).unwrap();
    let [scale, bias] = empty.depth_terms();
    for slice in 1..24_u8 {
        let edge = 2.0_f32.powf((f32::from(slice) - bias) / scale);
        let centre = i64::from(floor_millimeters(edge));
        let output =
            cluster_local_lights(&lights([light([0, centre, 0], 50)]), &camera, grid).unwrap();
        for step in -8..=8_i8 {
            let depth = crate::geometry::millimeter_to_meter(centre) + f32::from(step) * 0.005;
            let listed = cluster(&output, 10, 5, output.depth_slice(depth));
            assert!(listed.contains(&0), "slice {slice} depth {depth}");
        }
    }
}

fn floor_millimeters(meters: f32) -> u32 {
    let target = f64::from(meters) * 1000.0;
    let (mut low, mut high) = (0_u32, 9_000_000);
    while low < high {
        let middle = low + (high - low) / 2 + 1;
        if f64::from(middle) <= target {
            low = middle;
        } else {
            high = middle - 1;
        }
    }
    low
}

#[test]
fn left_handed_lights_use_the_mirrored_raster_and_positive_view_depth() {
    let camera = SceneView::with_convention(
        CameraPose {
            eye_millimeters: [0; 3],
            target_millimeters: [0, 1000, 0],
        },
        camera(100, 10_000),
        Viewport {
            width: 800,
            height: 600,
        },
        worldrunner_camera::ViewConvention {
            handedness: worldrunner_camera::ViewHandedness::DirectXLeftHanded,
        },
    )
    .unwrap();
    let sources = lights([
        light([2500, 5000, 800], 100),
        light([2500, -5000, 800], 100),
    ]);
    let result = cluster_local_lights(&sources, &camera, grid()).unwrap();
    let slice = result.depth_slice(5.0);
    assert_eq!(result.light_indices(2, 2, slice), &[0]);
    assert!(result.light_indices(5, 2, slice).is_empty());
    assert!(!result.indices().contains(&1));
}

fn check_close_planes(near: u32, far: u32) {
    let camera = view(near, far, [0; 3], [0, 1000, 0]);
    let grid = ClusterGrid::new(1, 1, 24).unwrap();
    match cluster_local_lights(&SceneLocalLights::empty(), &camera, grid) {
        Err(LightClustersError::UnsupportedProjection) => (),
        Err(other) => panic!("unexpected error: {other}"),
        Ok(result) => {
            let [scale, bias] = result.depth_terms();
            assert!(scale.is_finite() && bias.is_finite() && scale > 0.0);
            let [low, high] = camera.clip_distances_meters();
            assert_eq!(result.depth_slice(low), 0);
            assert_eq!(result.depth_slice(high), grid.depth_slices() - 1);
        }
    }
}

#[test]
fn narrow_clip_interval_never_indexes_past_the_last_slice() {
    check_close_planes(1_000_000, 1_000_010);
}

#[test]
fn indistinguishable_clip_logarithms_never_produce_infinite_terms() {
    check_close_planes(4_096_000, 4_096_001);
}
