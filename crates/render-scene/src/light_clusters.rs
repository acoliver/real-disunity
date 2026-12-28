use glam::{Mat4, Vec3, Vec4};
use thiserror::Error;
use worldrunner_render_plan::{SceneLocalLightParts, SceneLocalLights};

use crate::view::SceneView;

/// Maximum number of clusters allocated by one grid.
pub const MAXIMUM_LIGHT_CLUSTERS: u32 = 16_384;

/// Validated screen and logarithmic-depth dimensions for a cluster grid.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ClusterGrid {
    tiles_across: u32,
    tiles_down: u32,
    depth_slices: u32,
}

impl ClusterGrid {
    /// Creates a grid with nonzero dimensions, at most 65,535 per axis and at most [`MAXIMUM_LIGHT_CLUSTERS`] clusters.
    pub fn new(
        tiles_across: u32,
        tiles_down: u32,
        depth_slices: u32,
    ) -> Result<Self, LightClustersError> {
        let count = u64::from(tiles_across)
            .checked_mul(u64::from(tiles_down))
            .and_then(|area| area.checked_mul(u64::from(depth_slices)));
        if tiles_across == 0
            || tiles_down == 0
            || depth_slices == 0
            || tiles_across > u32::from(u16::MAX)
            || tiles_down > u32::from(u16::MAX)
            || depth_slices > u32::from(u16::MAX)
            || count.is_none_or(|value| value > u64::from(MAXIMUM_LIGHT_CLUSTERS))
        {
            return Err(LightClustersError::InvalidGridSize {
                tiles_across,
                tiles_down,
                depth_slices,
            });
        }
        Ok(Self {
            tiles_across,
            tiles_down,
            depth_slices,
        })
    }

    /// Number of horizontal tiles.
    pub const fn tiles_across(self) -> u32 {
        self.tiles_across
    }
    /// Number of vertical tiles.
    pub const fn tiles_down(self) -> u32 {
        self.tiles_down
    }
    /// Number of logarithmic depth slices.
    pub const fn depth_slices(self) -> u32 {
        self.depth_slices
    }
    fn total_clusters(self) -> usize {
        usize::try_from(
            u64::from(self.tiles_across)
                * u64::from(self.tiles_down)
                * u64::from(self.depth_slices),
        )
        .expect("validated cluster count fits usize")
    }
}

/// Why light clustering could not be computed for a view or grid.
#[derive(Clone, Copy, Debug, Error, PartialEq, Eq)]
pub enum LightClustersError {
    #[error(
        "cluster grid {tiles_across}x{tiles_down}x{depth_slices} must be nonzero and contain at most {MAXIMUM_LIGHT_CLUSTERS} clusters"
    )]
    InvalidGridSize {
        tiles_across: u32,
        tiles_down: u32,
        depth_slices: u32,
    },
    #[error("light clustering requires a finite perspective projection with a positive near plane")]
    UnsupportedProjection,
}

/// Offset and number of light indices belonging to one cluster.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ClusterRange {
    /// First element in [`LightClusters::indices`].
    pub first_index: u32,
    /// Number of consecutive indices for this cluster.
    pub count: u32,
}

/// Flat cluster membership data in x-fastest, then y, then depth-slice order.
#[derive(Clone, Debug, PartialEq)]
pub struct LightClusters {
    grid: ClusterGrid,
    ranges: Vec<ClusterRange>,
    indices: Vec<u32>,
    depth_scale: f32,
    depth_bias: f32,
}

impl LightClusters {
    /// Light indices of every cluster, addressed by [`ClusterRange`]. Each one indexes
    /// [`SceneLocalLights::as_slice`].
    pub fn indices(&self) -> &[u32] {
        &self.indices
    }
    /// `[scale, bias]` for `slice = max(trunc(log2(depth_meters) * scale + bias), 0)`.
    pub const fn depth_terms(&self) -> [f32; 2] {
        [self.depth_scale, self.depth_bias]
    }
    /// Applies the shader's logarithmic slice expression without an upper clamp.
    pub fn depth_slice(&self, depth_meters: f32) -> u32 {
        slice_index(depth_meters, self.depth_scale, self.depth_bias, u32::MAX)
    }
    /// Returns the flat index range for `(x, y, slice)` in x-fastest order.
    ///
    /// # Panics
    /// When the cluster is outside the grid.
    pub fn cluster_range(&self, x: u32, y: u32, slice: u32) -> ClusterRange {
        self.ranges[self.offset(x, y, slice)]
    }
    pub fn cluster_count(&self, x: u32, y: u32, slice: u32) -> u32 {
        self.cluster_range(x, y, slice).count
    }
    pub fn light_indices(&self, x: u32, y: u32, slice: u32) -> &[u32] {
        let range = self.cluster_range(x, y, slice);
        let start = usize::try_from(range.first_index).expect("bounded index offset");
        let count = usize::try_from(range.count).expect("bounded cluster light count");
        &self.indices[start..start + count]
    }
    fn offset(&self, x: u32, y: u32, slice: u32) -> usize {
        assert!(
            x < self.grid.tiles_across
                && y < self.grid.tiles_down
                && slice < self.grid.depth_slices,
            "cluster ({x}, {y}, {slice}) is outside {:?}",
            self.grid
        );
        usize::try_from((slice * self.grid.tiles_down + y) * self.grid.tiles_across + x)
            .expect("validated cluster index")
    }
}

#[derive(Clone, Copy)]
struct CameraData {
    view: Mat4,
    projection: Mat4,
    grid: ClusterGrid,
    near: f32,
    far: f32,
    depth_scale: f32,
    depth_bias: f32,
}

#[derive(Clone, Copy)]
struct Sphere {
    centre: Vec3,
    radius: f32,
}

#[derive(Clone, Copy)]
struct TileBounds {
    left: u32,
    right: u32,
    top: u32,
    bottom: u32,
}

/// Computes ordered light memberships for each screen tile and logarithmic depth slice.
pub fn cluster_local_lights(
    lights: &SceneLocalLights,
    view: &SceneView,
    grid: ClusterGrid,
) -> Result<LightClusters, LightClustersError> {
    let camera = camera_data(view, grid)?;
    let mut ranges = vec![ClusterRange::default(); grid.total_clusters()];
    if lights.as_slice().is_empty() {
        return Ok(LightClusters {
            grid,
            ranges,
            indices: Vec::new(),
            depth_scale: camera.depth_scale,
            depth_bias: camera.depth_bias,
        });
    }
    let mut counts = vec![0_u32; grid.total_clusters()];
    for light in lights.as_slice() {
        let parts = light.parts();
        if active(parts) {
            visit_light_clusters(parts, camera, |index| counts[index] += 1);
        }
    }
    let total = ranges_from_counts(&counts, &mut ranges);
    let mut indices = vec![0_u32; total];
    for range in &mut ranges {
        range.count = range.first_index;
    }
    for (light_index, light) in lights.as_slice().iter().enumerate() {
        let parts = light.parts();
        if active(parts) {
            visit_light_clusters(parts, camera, |cluster| {
                let cursor =
                    usize::try_from(ranges[cluster].count).expect("bounded cluster cursor");
                indices[cursor] = u32::try_from(light_index).expect("local light count is bounded");
                ranges[cluster].count += 1;
            });
        }
    }
    for range in &mut ranges {
        range.count -= range.first_index;
    }
    Ok(LightClusters {
        grid,
        ranges,
        indices,
        depth_scale: camera.depth_scale,
        depth_bias: camera.depth_bias,
    })
}

fn camera_data(view: &SceneView, grid: ClusterGrid) -> Result<CameraData, LightClustersError> {
    let [near, far] = view.clip_distances_meters();
    let resolved = view.resolved_view();
    let projection = resolved.reconstruction_projection_matrix();
    let perspective_w =
        projection.w_axis.z.abs() > f32::EPSILON && projection.w_axis.w.abs() <= f32::EPSILON;
    if !perspective_w || !near.is_finite() || near <= 0.0 || !far.is_finite() || far <= near {
        return Err(LightClustersError::UnsupportedProjection);
    }
    let [depth_scale, depth_bias] = depth_terms(near, far, grid.depth_slices)?;
    Ok(CameraData {
        view: resolved.reconstruction_view_matrix(),
        projection,
        grid,
        near,
        far,
        depth_scale,
        depth_bias,
    })
}

fn active(parts: SceneLocalLightParts) -> bool {
    parts.intensity_micro != 0 && parts.color.channels() != [0; 3] && parts.layer_mask != 0
}

fn ranges_from_counts(counts: &[u32], ranges: &mut [ClusterRange]) -> usize {
    let mut next = 0_u32;
    for (range, &count) in ranges.iter_mut().zip(counts) {
        range.first_index = next;
        range.count = count;
        next += count;
    }
    usize::try_from(next).expect("bounded cluster membership count")
}

fn depth_terms(near: f32, far: f32, slices: u32) -> Result<[f32; 2], LightClustersError> {
    let near_log = near.log2();
    let far_log = far.log2();
    let span = far_log - near_log;
    if !span.is_finite() || span <= 0.0 {
        return Err(LightClustersError::UnsupportedProjection);
    }
    let slice_count = f32::from(u16::try_from(slices).expect("validated depth slice count"));
    let scale = (slice_count - 0.75) / span;
    let bias = -near_log * scale;
    let near_value = near_log.mul_add(scale, bias);
    let far_value = far_log.mul_add(scale, bias);
    let near_unfused = near_log * scale + bias;
    let far_unfused = far_log * scale + bias;
    let last_slice = f32::from(u16::try_from(slices - 1).expect("validated depth slice count"));
    if !scale.is_finite()
        || !bias.is_finite()
        || scale <= 0.0
        || near_value.max(near_unfused) >= 1.0
        || far_value.min(far_unfused) < last_slice
        || far_value.max(far_unfused) >= slice_count
    {
        return Err(LightClustersError::UnsupportedProjection);
    }
    Ok([scale, bias])
}

fn visit_light_clusters(
    parts: SceneLocalLightParts,
    camera: CameraData,
    mut visit: impl FnMut(usize),
) {
    let sphere = light_sphere(parts, camera.view);
    let depth = -sphere.centre.z;
    if depth + sphere.radius < camera.near || depth - sphere.radius > camera.far {
        return;
    }
    if !sphere_visible_laterally(sphere, camera.projection) {
        return;
    }
    let bounds = tile_bounds(sphere, camera);
    let low = (depth - sphere.radius).max(camera.near);
    let high = (depth + sphere.radius).min(camera.far);
    let slice_for = |depth| {
        slice_index(
            depth,
            camera.depth_scale,
            camera.depth_bias,
            camera.grid.depth_slices - 1,
        )
    };
    let first = slice_for(low);
    let last = slice_for(high);
    for y in bounds.top..=bounds.bottom {
        for x in bounds.left..=bounds.right {
            if !sphere_reaches_lateral_cluster(sphere, x, y, camera) {
                continue;
            }
            for slice in first..=last {
                let low =
                    slice_depth(slice, camera.depth_scale, camera.depth_bias).max(camera.near);
                let high =
                    slice_depth(slice + 1, camera.depth_scale, camera.depth_bias).min(camera.far);
                if sphere_reaches_depth(sphere, low, high) {
                    let index = usize::try_from(
                        (slice * camera.grid.tiles_down + y) * camera.grid.tiles_across + x,
                    )
                    .expect("validated cluster index");
                    visit(index);
                }
            }
        }
    }
}

fn light_sphere(parts: SceneLocalLightParts, view: Mat4) -> Sphere {
    let position = Vec3::from_array(
        parts
            .position_millimeters
            .map(crate::geometry::millimeter_to_meter),
    );
    let centre = view.transform_point3(position);
    Sphere {
        centre,
        radius: crate::view::meters_scalar(parts.range_millimeters),
    }
}

fn tile_bounds(sphere: Sphere, camera: CameraData) -> TileBounds {
    let grid = camera.grid;
    let depth = -sphere.centre.z;
    if depth - sphere.radius <= camera.near || depth <= sphere.radius {
        return TileBounds {
            left: 0,
            right: grid.tiles_across - 1,
            top: 0,
            bottom: grid.tiles_down - 1,
        };
    }
    let mut ndc = [
        f32::INFINITY,
        f32::INFINITY,
        f32::NEG_INFINITY,
        f32::NEG_INFINITY,
    ];
    for dx in [-1.0, 1.0] {
        for dy in [-1.0, 1.0] {
            for dz in [-1.0, 1.0] {
                let point = sphere.centre + Vec3::new(dx, dy, dz) * sphere.radius;
                let clip = camera.projection * point.extend(1.0);
                let x = clip.x / clip.w;
                let y = clip.y / clip.w;
                ndc[0] = ndc[0].min(x);
                ndc[1] = ndc[1].min(y);
                ndc[2] = ndc[2].max(x);
                ndc[3] = ndc[3].max(y);
            }
        }
    }
    tile_range(ndc, grid)
}

fn tile_range(ndc: [f32; 4], grid: ClusterGrid) -> TileBounds {
    let across = small_integer_as_f32(grid.tiles_across);
    let down = small_integer_as_f32(grid.tiles_down);
    let left = ((ndc[0] + 1.0) * 0.5 * across).floor();
    let right = ((ndc[2] + 1.0) * 0.5 * across).floor();
    let top = ((1.0 - ndc[3]) * 0.5 * down).floor();
    let bottom = ((1.0 - ndc[1]) * 0.5 * down).floor();
    TileBounds {
        left: floor_to_grid(left, grid.tiles_across),
        right: floor_to_grid(right, grid.tiles_across),
        top: floor_to_grid(top, grid.tiles_down),
        bottom: floor_to_grid(bottom, grid.tiles_down),
    }
}

fn sphere_reaches_lateral_cluster(sphere: Sphere, x: u32, y: u32, camera: CameraData) -> bool {
    let width = small_integer_as_f32(camera.grid.tiles_across);
    let height = small_integer_as_f32(camera.grid.tiles_down);
    let left = small_integer_as_f32(x) * 2.0 / width - 1.0;
    let right = small_integer_as_f32(x + 1) * 2.0 / width - 1.0;
    let top = 1.0 - small_integer_as_f32(y) * 2.0 / height;
    let bottom = 1.0 - small_integer_as_f32(y + 1) * 2.0 / height;
    let rows = matrix_rows(camera.projection);
    [
        rows[0] - rows[3] * left,
        rows[3] * right - rows[0],
        rows[3] * top - rows[1],
        rows[1] - rows[3] * bottom,
    ]
    .into_iter()
    .all(|plane| plane_contains_sphere(plane, sphere))
}

fn sphere_reaches_depth(sphere: Sphere, low: f32, high: f32) -> bool {
    plane_contains_sphere(depth_plane(0.0, 0.0, -1.0, -low), sphere)
        && plane_contains_sphere(depth_plane(0.0, 0.0, 1.0, high), sphere)
}

fn sphere_visible_laterally(sphere: Sphere, projection: Mat4) -> bool {
    let rows = matrix_rows(projection);
    [
        rows[3] + rows[0],
        rows[3] - rows[0],
        rows[3] + rows[1],
        rows[3] - rows[1],
    ]
    .into_iter()
    .all(|plane| plane_contains_sphere(plane, sphere))
}

fn small_integer_as_f32(value: u32) -> f32 {
    f32::from(u16::try_from(value).expect("grid dimensions fit u16"))
}

fn floor_to_grid(value: f32, dimension: u32) -> u32 {
    floor_u32(value.max(0.0), dimension - 1)
}

fn floor_u32(value: f32, maximum: u32) -> u32 {
    let target = f64::from(value.floor());
    let (mut low, mut high) = (0, maximum);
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

fn depth_plane(x: f32, y: f32, z: f32, w: f32) -> Vec4 {
    Vec4::new(x, y, z, w)
}
fn plane_contains_sphere(plane: Vec4, sphere: Sphere) -> bool {
    let normal = plane.truncate();
    let norm = normal.length();
    let rounding_margin =
        (sphere.centre.length() + sphere.radius + plane.w.abs() / norm + 1.0) * 8.0 * f32::EPSILON;
    normal.dot(sphere.centre) + plane.w >= -(sphere.radius + rounding_margin) * norm
}
fn matrix_rows(matrix: Mat4) -> [Vec4; 4] {
    [
        Vec4::new(
            matrix.x_axis.x,
            matrix.y_axis.x,
            matrix.z_axis.x,
            matrix.w_axis.x,
        ),
        Vec4::new(
            matrix.x_axis.y,
            matrix.y_axis.y,
            matrix.z_axis.y,
            matrix.w_axis.y,
        ),
        Vec4::new(
            matrix.x_axis.z,
            matrix.y_axis.z,
            matrix.z_axis.z,
            matrix.w_axis.z,
        ),
        Vec4::new(
            matrix.x_axis.w,
            matrix.y_axis.w,
            matrix.z_axis.w,
            matrix.w_axis.w,
        ),
    ]
}
fn slice_index(depth: f32, scale: f32, bias: f32, maximum: u32) -> u32 {
    floor_u32((depth.log2() * scale + bias).max(0.0), maximum)
}
fn slice_depth(slice: u32, scale: f32, bias: f32) -> f32 {
    2.0_f32.powf((small_integer_as_f32(slice) - bias) / scale)
}
