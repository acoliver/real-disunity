//! Camera-dependent quadtree selection. Leaves always cover the entire grid.
pub use super::height_bounds::TerrainHeightBounds;
use glam::{Mat4, Vec3};
use worldrunner_render_plan::{SceneTerrain, TerrainStreamingPolicy};

/// A rectangular sample window, with inclusive endpoints and a power-of-two stride.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct TerrainChunk {
    pub minimum: [u32; 2],
    pub maximum: [u32; 2],
    pub stride: u32,
}
impl TerrainChunk {
    pub fn root(terrain: &SceneTerrain, policy: TerrainStreamingPolicy) -> Self {
        let maximum = [terrain.columns() - 1, terrain.rows() - 1];
        let cells = maximum[0].max(maximum[1]);
        let stride = cells.div_ceil(policy.chunk_intervals()).next_power_of_two();
        Self {
            minimum: [0; 2],
            maximum,
            stride,
        }
    }
    fn span(self) -> u32 {
        (self.maximum[0] - self.minimum[0]).max(self.maximum[1] - self.minimum[1])
    }
    /// Splits the window without reducing the longest axis below the minimum.
    /// Partial windows and rectangular grids can have shorter other axes.
    pub fn children(self, minimum_leaf_texels: u32) -> Option<Vec<Self>> {
        if self.stride == 1 && self.span() / 2 < minimum_leaf_texels {
            return None;
        }
        let middle = std::array::from_fn::<_, 2, _>(|axis| {
            self.minimum[axis] + (self.maximum[axis] - self.minimum[axis]) / 2
        });
        let xs = if middle[0] > self.minimum[0] {
            vec![(self.minimum[0], middle[0]), (middle[0], self.maximum[0])]
        } else {
            vec![(self.minimum[0], self.maximum[0])]
        };
        let ys = if middle[1] > self.minimum[1] {
            vec![(self.minimum[1], middle[1]), (middle[1], self.maximum[1])]
        } else {
            vec![(self.minimum[1], self.maximum[1])]
        };
        if xs.len() * ys.len() == 1 {
            return None;
        }
        Some(
            ys.into_iter()
                .flat_map(|(south, north)| {
                    xs.iter().map(move |&(west, east)| Self {
                        minimum: [west, south],
                        maximum: [east, north],
                        stride: (self.stride / 2).max(1),
                    })
                })
                .collect(),
        )
    }
}

/// Admitted next leaves in chunk-key order and complete chunk uploads.
/// Removed leaves are evicted; upload priority is independent of resident order.
/// A replacement is admitted only when every chunk it uploads is ready, so the
/// current leaves keep covering the grid while a replacement's meshes are built.
#[derive(Debug)]
pub struct TerrainSelection {
    pub leaves: Vec<TerrainChunk>,
    pub uploads: Vec<TerrainChunk>,
    /// Chunks of replacements the budget admits that wait for their meshes, in priority order.
    pub unready: Vec<TerrainChunk>,
    /// Built chunks kept for a later frame: those of admitted replacements that wait for an
    /// unready sibling, and built prefetched chunks.
    pub held: Vec<TerrainChunk>,
    /// Unbuilt chunks of the next replacements past this frame's upload budget, in priority
    /// order, so that their meshes are built while this frame's uploads are drawn.
    pub prefetch: Vec<TerrainChunk>,
    /// Desired selection and replacement work remaining after budget admission.
    pub observation: TerrainSelectionObservation,
}

/// Desired selection compared with admitted coverage, including blocked merges.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct TerrainSelectionObservation {
    pub selected_leaves: usize,
    pub drawn_at_detail: usize,
    pub drawn_coarse: usize,
    pub unresolved_leaves: usize,
}

pub(crate) fn observe(
    terrain: &SceneTerrain,
    bounds: &TerrainHeightBounds,
    current: &[TerrainChunk],
    matrix: Mat4,
    viewport: [u32; 2],
) -> TerrainSelectionObservation {
    observation(
        &desired(terrain, bounds, current, matrix, viewport),
        current,
    )
}

fn observation(desired: &[TerrainChunk], leaves: &[TerrainChunk]) -> TerrainSelectionObservation {
    let refinements = Nested::new(desired);
    let drawn_coarse = leaves
        .iter()
        .filter(|leaf| refinements.inside(**leaf))
        .count();
    let drawn = Nested::new(leaves);
    TerrainSelectionObservation {
        selected_leaves: desired.len(),
        drawn_at_detail: leaves.len() - drawn_coarse,
        drawn_coarse,
        unresolved_leaves: desired.iter().filter(|node| !drawn.has(**node)).count(),
    }
}

/// Refines by projected cell footprint. Cached splits merge below 1/1.2 of the
/// threshold. Every replacement is atomic, so budget pressure retains coverage.
/// Resident limits include old leaves and replacement uploads during preparation.
/// Every chunk counts as ready, so the selection never waits for a mesh.
pub fn select(
    terrain: &SceneTerrain,
    bounds: &TerrainHeightBounds,
    current: &[TerrainChunk],
    matrix: Mat4,
    viewport: [u32; 2],
) -> TerrainSelection {
    select_with_retired(terrain, bounds, current, matrix, viewport, 0, &|_| true)
}

/// The leaves, uploads and replacement work of one selection, built up in admission order.
struct Plan<'a> {
    leaves: Vec<TerrainChunk>,
    uploads: Vec<TerrainChunk>,
    /// Chunks of admitted replacements that wait on a mesh, ready or not.
    held: Vec<TerrainChunk>,
    /// Chunks of replacements past the upload budget, ready or not.
    prefetch: Vec<TerrainChunk>,
    ready: &'a dyn Fn(TerrainChunk) -> bool,
}
impl<'a> Plan<'a> {
    fn new(current: &[TerrainChunk], ready: &'a dyn Fn(TerrainChunk) -> bool) -> Self {
        Self {
            leaves: current.to_vec(),
            uploads: Vec::new(),
            held: Vec::new(),
            prefetch: Vec::new(),
            ready,
        }
    }
    /// Held replacements count against every budget as if they were uploaded, so that the
    /// plan equals the one for fully built meshes and a build is requested only for work the
    /// budget would admit.
    fn admitted(&self) -> usize {
        self.uploads.len() + self.held.len()
    }
    fn is_ready(&self, chunk: TerrainChunk) -> bool {
        (self.ready)(chunk)
    }
    /// Requests a replacement the upload budget defers by one frame. Without this the worker
    /// idles in every frame that admits a full budget, which halves refinement throughput.
    /// Prefetch is limited to one more frame's budget and to the resident limit.
    fn prefetch(
        &mut self,
        children: &[TerrainChunk],
        occupied: usize,
        policy: TerrainStreamingPolicy,
    ) {
        let requested = self.prefetch.len() + children.len();
        if requested <= policy.uploads_per_frame() as usize
            && occupied + self.admitted() + requested <= policy.maximum_resident_chunks() as usize
        {
            self.prefetch.extend_from_slice(children);
        }
    }
    fn finish(self, desired: &[TerrainChunk]) -> TerrainSelection {
        let (mut held, unready): (Vec<_>, _) = self
            .held
            .into_iter()
            .partition(|chunk| (self.ready)(*chunk));
        let (built, prefetch): (Vec<_>, _) = self
            .prefetch
            .into_iter()
            .partition(|chunk| (self.ready)(*chunk));
        held.extend(built);
        let mut leaves = self.leaves;
        leaves.sort_unstable();
        TerrainSelection {
            observation: observation(desired, &leaves),
            leaves,
            uploads: self.uploads,
            unready,
            held,
            prefetch,
        }
    }
}

/// `ready` says whether a chunk's mesh is built. A replacement with an unbuilt chunk is
/// held back and reported in `unready`, and its leaves keep being drawn.
pub(crate) fn select_with_retired(
    terrain: &SceneTerrain,
    bounds: &TerrainHeightBounds,
    current: &[TerrainChunk],
    matrix: Mat4,
    viewport: [u32; 2],
    retired: usize,
    ready: &dyn Fn(TerrainChunk) -> bool,
) -> TerrainSelection {
    let policy = terrain.streaming_policy().expect("streaming policy");
    let mut plan = Plan::new(current, ready);
    let desired = desired(terrain, bounds, current, matrix, viewport);
    merge(
        terrain,
        TerrainChunk::root(terrain, policy),
        &desired,
        &mut plan,
    );
    if current.len() + retired + plan.admitted() > policy.maximum_resident_chunks() as usize {
        plan = Plan::new(current, ready);
    }
    refine(
        terrain,
        bounds,
        &desired,
        matrix,
        viewport,
        current.len() + retired,
        &mut plan,
    );
    plan.finish(&desired)
}

fn refine(
    terrain: &SceneTerrain,
    bounds: &TerrainHeightBounds,
    desired: &[TerrainChunk],
    matrix: Mat4,
    viewport: [u32; 2],
    occupied: usize,
    plan: &mut Plan<'_>,
) {
    let policy = terrain.streaming_policy().expect("streaming policy");
    // Each leaf's footprint is projected once, not once per comparison of the sort.
    let mut candidates: Vec<_> = plan
        .leaves
        .iter()
        .map(|leaf| (error(terrain, bounds, *leaf, matrix, viewport), *leaf))
        .collect();
    candidates.sort_by(|(error_a, a), (error_b, b)| {
        error_b
            .total_cmp(error_a)
            .then_with(|| b.stride.cmp(&a.stride))
            .then_with(|| {
                // Only opted-in stride-one levels need span to distinguish their depth.
                if a.stride == 1 && policy.minimum_leaf_texels() < policy.chunk_intervals() {
                    b.span().cmp(&a.span())
                } else {
                    std::cmp::Ordering::Equal
                }
            })
            .then_with(|| a.cmp(b))
    });
    let refinements = Nested::new(desired);
    for (_, node) in candidates {
        let Some(children) = node.children(policy.minimum_leaf_texels()) else {
            continue;
        };
        if !refinements.inside(node) {
            continue;
        }
        if plan.admitted() + children.len() > policy.uploads_per_frame() as usize
            || occupied + plan.admitted() + children.len()
                > policy.maximum_resident_chunks() as usize
        {
            plan.prefetch(&children, occupied, policy);
            continue;
        }
        if children.iter().all(|child| plan.is_ready(*child)) {
            plan.leaves.retain(|leaf| *leaf != node);
            plan.leaves.extend(children.iter().copied());
            plan.uploads.extend(children);
        } else {
            plan.held.extend(children);
        }
    }
}

fn merge(
    terrain: &SceneTerrain,
    node: TerrainChunk,
    desired: &[TerrainChunk],
    plan: &mut Plan<'_>,
) {
    if plan.leaves.contains(&node) {
        return;
    }
    let policy = terrain.streaming_policy().expect("streaming policy");
    if desired.contains(&node) {
        if plan.admitted() == 0 && plan.leaves.len() < policy.maximum_resident_chunks() as usize {
            if plan.is_ready(node) {
                plan.leaves.retain(|leaf| !contains(node, *leaf));
                plan.leaves.push(node);
                plan.uploads.push(node);
            } else {
                plan.held.push(node);
            }
        }
    } else if let Some(children) = node.children(policy.minimum_leaf_texels()) {
        for child in children {
            merge(terrain, child, desired, plan);
        }
    }
}
/// The chunks a shadow cascade casts terrain from: the quadtree selection for the cascade's
/// light matrix at `size` texels square, refined from the root without upload or resident
/// budgets, and never finer than the `camera` leaves. A cascade texel covers far more ground
/// than the camera pixel the drawn chunks were refined for, so casting the camera's chunks
/// spends most of the caster time on triangles the shadow map cannot resolve; where the camera
/// draws coarser than the cascade would, the camera's detail is already enough.
pub(crate) fn caster_leaves(
    terrain: &SceneTerrain,
    matrix: Mat4,
    size: u32,
    camera: &[TerrainChunk],
) -> Vec<TerrainChunk> {
    let policy = terrain.streaming_policy().expect("streaming policy");
    let threshold = f64::from(policy.split_error_millipixels()) / 1000.0;
    let camera = Nested::new(camera);
    let mut pending = vec![TerrainChunk::root(terrain, policy)];
    let mut leaves = Vec::new();
    while let Some(node) = pending.pop() {
        let split = camera.inside(node)
            && footprint(terrain, node, matrix, [size, size], elevation(terrain)) > threshold;
        match node.children(policy.minimum_leaf_texels()) {
            Some(children) if split => pending.extend(children),
            _ => leaves.push(node),
        }
    }
    leaves.sort_unstable();
    leaves
}
fn desired(
    terrain: &SceneTerrain,
    bounds: &TerrainHeightBounds,
    current: &[TerrainChunk],
    matrix: Mat4,
    viewport: [u32; 2],
) -> Vec<TerrainChunk> {
    let policy = terrain.streaming_policy().expect("streaming policy");
    let mut pending = vec![TerrainChunk::root(terrain, policy)];
    let mut selected = Vec::new();
    let leaves = Nested::new(current);
    while let Some(node) = pending.pop() {
        let refined = leaves.inside(node);
        let footprint = error(terrain, bounds, node, matrix, viewport);
        let threshold = f64::from(policy.split_error_millipixels());
        let subdivide = if refined {
            footprint >= threshold / 1200.0
        } else {
            footprint > threshold / 1000.0
        };
        if subdivide && let Some(children) = node.children(policy.minimum_leaf_texels()) {
            pending.extend(children);
        } else {
            selected.push(node);
        }
    }
    selected
}

/// Chunks sorted by their minimum corner, so that the ones that can lie inside a window are a
/// contiguous run: those whose first minimum coordinate falls within the window's span.
pub(super) struct Nested(Vec<TerrainChunk>);
impl Nested {
    pub(super) fn new(chunks: &[TerrainChunk]) -> Self {
        let mut sorted = chunks.to_vec();
        sorted.sort_unstable();
        Self(sorted)
    }
    /// Whether a chunk other than `parent` lies inside it.
    pub(super) fn inside(&self, parent: TerrainChunk) -> bool {
        let start = self
            .0
            .partition_point(|chunk| chunk.minimum[0] < parent.minimum[0]);
        self.0[start..]
            .iter()
            .take_while(|chunk| chunk.minimum[0] <= parent.maximum[0])
            .any(|chunk| *chunk != parent && contains(parent, *chunk))
    }
    pub(super) fn has(&self, chunk: TerrainChunk) -> bool {
        self.0.binary_search(&chunk).is_ok()
    }
}

fn contains(parent: TerrainChunk, child: TerrainChunk) -> bool {
    (0..2).all(|axis| {
        parent.minimum[axis] <= child.minimum[axis] && parent.maximum[axis] >= child.maximum[axis]
    })
}

/// Maximum projected cell-axis footprint, sampled at the chunk's eight bounding corners.
/// A near-plane intersection requests finest geometry rather than dividing by zero.
pub fn error(
    terrain: &SceneTerrain,
    bounds: &TerrainHeightBounds,
    node: TerrainChunk,
    matrix: Mat4,
    viewport: [u32; 2],
) -> f64 {
    footprint(terrain, node, matrix, viewport, bounds.elevation(node))
}

pub(super) fn footprint(
    terrain: &SceneTerrain,
    node: TerrainChunk,
    matrix: Mat4,
    viewport: [u32; 2],
    height: [f32; 2],
) -> f64 {
    let points = points(terrain, node, height);
    let clips = points.map(|point| matrix * point.extend(1.0));
    if outside(&clips) {
        return 0.0;
    }
    let policy = terrain.streaming_policy().expect("streaming policy");
    let cap = policy.chunk_intervals();
    // Opted-in leaves keep shrinking the nominal footprint below the mesh cap
    // even though source sampling stays at stride one.
    let fraction = if policy.minimum_leaf_texels() == cap {
        1.0
    } else {
        f32::from(u16::try_from(node.span().min(cap)).expect("bounded cell cap"))
            / f32::from(u16::try_from(cap).expect("bounded cell cap"))
    };
    let cell = crate::geometry::millimeter_to_meter(
        i64::from(node.stride) * i64::from(terrain.sample_spacing_millimeters()),
    ) * fraction;
    let mut result = 0.0_f64;
    for (point, clip) in points.into_iter().zip(clips) {
        if clip.w <= 0.0 {
            return f64::INFINITY;
        }
        for axis in [Vec3::X, Vec3::Y, Vec3::Z] {
            let next = matrix * (point + axis * cell).extend(1.0);
            if next.w <= 0.0 {
                return f64::INFINITY;
            }
            let delta = (next.truncate() / next.w - clip.truncate() / clip.w).abs();
            result = result
                .max(f64::from(delta.x) * f64::from(viewport[0]) / 2.0)
                .max(f64::from(delta.y) * f64::from(viewport[1]) / 2.0);
        }
    }
    result
}
/// World bounds of a chunk's geometry: its sample corners across the terrain's elevation
/// range, down to the skirt one metre below the lowest sample.
pub(crate) fn chunk_bounds(terrain: &SceneTerrain, node: TerrainChunk) -> [Vec3; 2] {
    let corners = points(terrain, node, elevation(terrain));
    let mut minimum = corners.iter().copied().fold(Vec3::INFINITY, Vec3::min);
    let maximum = corners.iter().copied().fold(Vec3::NEG_INFINITY, Vec3::max);
    minimum.z -= 1.0;
    [minimum, maximum]
}

/// Positions in `chunks` from the nearest chunk to `eye` to the farthest, measured to the
/// nearest point of each chunk's world bounds. Chunks at equal distance keep their order.
///
/// Camera passes draw terrain in this order so near terrain fills depth first and hidden
/// terrain behind it fails the depth test before it is shaded.
pub(crate) fn camera_order(
    terrain: &SceneTerrain,
    chunks: &[TerrainChunk],
    eye: Vec3,
) -> Vec<usize> {
    let distances: Vec<f32> = chunks
        .iter()
        .map(|chunk| {
            let [low, high] = chunk_bounds(terrain, *chunk);
            eye.clamp(low, high).distance_squared(eye)
        })
        .collect();
    let mut order: Vec<usize> = (0..chunks.len()).collect();
    order.sort_by(|a, b| distances[*a].total_cmp(&distances[*b]));
    order
}

pub(super) fn points(terrain: &SceneTerrain, node: TerrainChunk, height: [f32; 2]) -> [Vec3; 8] {
    std::array::from_fn(|index| {
        let x = if index & 1 == 0 {
            node.minimum[0]
        } else {
            node.maximum[0]
        };
        let y = if index & 2 == 0 {
            node.minimum[1]
        } else {
            node.maximum[1]
        };
        Vec3::new(
            crate::geometry::millimeter_to_meter(
                terrain.origin_east_millimeters()
                    + i64::from(x) * i64::from(terrain.sample_spacing_millimeters()),
            ),
            crate::geometry::millimeter_to_meter(
                terrain.origin_north_millimeters()
                    + i64::from(y) * i64::from(terrain.sample_spacing_millimeters()),
            ),
            height[index / 4],
        )
    })
}
fn outside(clips: &[glam::Vec4; 8]) -> bool {
    (0..6).any(|plane| {
        clips.iter().all(|p| match plane {
            0 => p.x < -p.w,
            1 => p.x > p.w,
            2 => p.y < -p.w,
            3 => p.y > p.w,
            4 => p.z < 0.0,
            _ => p.z > p.w,
        })
    })
}

pub(super) fn elevation(terrain: &SceneTerrain) -> [f32; 2] {
    terrain
        .elevation_bounds()
        .map(|height| crate::geometry::millimeter_to_meter(i64::from(height)))
}
