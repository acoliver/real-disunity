// The terrain's surface as every terrain pass reads it: the heightfield's grid and surface table
// in `terrain`, the CPU's final sample positions and chunk planes in `terrain_plane_data`, and
// the normals the stock terrain lights and shadows with. A game pass that draws the lent chunks
// binds the lent terrain uniform and plane data at group 1, bindings 0 and 23, and calls these.
struct TerrainSurface {
    // rgb is the authored tint as a fraction (neutral is 1.0, not 0.0), and w
    // is the blur radius already converted from world distance into grid
    // texels, because this shader walks the grid in texels.
    tint_and_blur: vec4<f32>,
    // Authored cosine, sine and palette layer. Surface zero also stores
    // terrain-wide strength bits XOR 1.0 bits, preserving neutral-zero padding.
    rotation_and_layer: vec3<f32>,
    normal_strength_bits: u32,
}

struct Terrain {
    // Grid origin east and north in metres, the sample spacing in metres, and
    // the material UV scale in tiles per metre.
    origin_and_spacing: vec4<f32>,
    // Grid columns and rows, how many of the surface slots are addressed, and
    // one word of padding.
    dimensions_and_count: vec4<u32>,
    surfaces: array<TerrainSurface, 256>,
}

// The terrain binds at the same group the environment binds its material to,
// because terrain is the alternative to a material rather than an addition to
// one. Nothing draws with both.
@group(1) @binding(0) var<uniform> terrain: Terrain;

// Converts a scene-space position to fractional grid coordinates. This is the
// exact inverse of the placement the mesh builder uses, and it has to be: a
// disagreement here would slide the materials off the landform they belong to,
// which looks like bad authoring rather than like a bug in this line.
fn world_to_grid(world_east: f32, world_north: f32) -> vec2<f32> {
    let origin = terrain.origin_and_spacing;
    return vec2<f32>(
        (world_east - origin.x) / origin.z,
        (world_north - origin.y) / origin.z,
    );
}

// These are the CPU's final f32 coordinates, not a second conversion of the
// integer heightfield. Axis positions include shortened cells and origin rounding.
@group(1) @binding(23) var<storage, read> terrain_plane_data: array<u32>;

fn terrain_sample_position(sample: vec2<u32>) -> vec3<f32> {
    return vec3<f32>(
        bitcast<f32>(terrain_plane_data[terrain_plane_data[0] + sample.x]),
        bitcast<f32>(terrain_plane_data[terrain_plane_data[1] + sample.y]),
        bitcast<f32>(terrain_plane_data[terrain_plane_data[2] + sample.y * terrain.dimensions_and_count.x + sample.x]),
    );
}

// Origin subtraction and division can round across a stored mesh boundary.
// Correct the candidate against selected samples; the outer edge stays in the last cell.
fn terrain_axis_cell(world: f32, axis: u32, candidate: u32, window: vec3<u32>, cells: u32) -> u32 {
    let offset = terrain_plane_data[axis];
    var cell = candidate;
    while cell > 0u && world < bitcast<f32>(terrain_plane_data[offset + window.x + cell * window.z]) {
        cell -= 1u;
    }
    while cell + 1u < cells && world >= bitcast<f32>(terrain_plane_data[offset + min(window.x + (cell + 1u) * window.z, window.y)]) {
        cell += 1u;
    }
    return cell;
}

fn terrain_cell(world_xy: vec2<f32>, descriptor: u32) -> vec2<u32> {
    let minimum = vec2<u32>(terrain_plane_data[descriptor], terrain_plane_data[descriptor + 1u]);
    let maximum = vec2<u32>(terrain_plane_data[descriptor + 2u], terrain_plane_data[descriptor + 3u]);
    let stride = terrain_plane_data[descriptor + 4u];
    let cells = vec2<u32>(terrain_plane_data[descriptor + 5u], terrain_plane_data[descriptor + 6u]) - 1u;
    let grid = max(world_to_grid(world_xy.x, world_xy.y) - vec2<f32>(minimum), vec2<f32>(0.0));
    let candidate = min(vec2<u32>(floor(grid / f32(stride))), cells - 1u);
    return vec2<u32>(
        terrain_axis_cell(world_xy.x, 0u, candidate.x, vec3<u32>(minimum.x, maximum.x, stride), cells.x),
        terrain_axis_cell(world_xy.y, 1u, candidate.y, vec3<u32>(minimum.y, maximum.y, stride), cells.y),
    );
}

fn terrain_face_normal(world_xy: vec2<f32>, plane_index: u32, skirt_axis: vec2<f32>) -> vec3<f32> {
    if skirt_axis.x > 0.0 { return vec3<f32>(1.0, 0.0, 0.0); }
    if skirt_axis.y > 0.0 { return vec3<f32>(0.0, 1.0, 0.0); }
    let descriptor = terrain_plane_data[3] + plane_index * 8u;
    let minimum = vec2<u32>(terrain_plane_data[descriptor], terrain_plane_data[descriptor + 1u]);
    let maximum = vec2<u32>(terrain_plane_data[descriptor + 2u], terrain_plane_data[descriptor + 3u]);
    let stride = terrain_plane_data[descriptor + 4u];
    let cell = terrain_cell(world_xy, descriptor);
    let lo = minimum + cell * stride;
    let hi = min(lo + stride, maximum);
    let a = terrain_sample_position(lo);
    let c = terrain_sample_position(hi);
    let fraction = (world_xy - a.xy) / (c.xy - a.xy);
    if fraction.y <= fraction.x {
        let b = terrain_sample_position(vec2<u32>(hi.x, lo.y));
        return cross(b - a, c - a);
    }
    let d = terrain_sample_position(vec2<u32>(lo.x, hi.y));
    return cross(c - a, d - a);
}

// One full-resolution height, clamped to the grid.
fn terrain_height_at(sample: vec2<i32>) -> f32 {
    let last = vec2<i32>(terrain.dimensions_and_count.xy) - vec2<i32>(1);
    let clamped = vec2<u32>(clamp(sample, vec2<i32>(0), last));
    return bitcast<f32>(terrain_plane_data[terrain_plane_data[2] + clamped.y * terrain.dimensions_and_count.x + clamped.x]);
}

// The heightfield normal at one sample, from central differences that shorten to
// one-sided differences at the grid edge, as the CPU mesh builder computes it.
fn terrain_sample_normal(sample: vec2<i32>) -> vec3<f32> {
    let last = vec2<i32>(terrain.dimensions_and_count.xy) - vec2<i32>(1);
    let low = max(sample - vec2<i32>(1), vec2<i32>(0));
    let high = min(sample + vec2<i32>(1), last);
    let run = vec2<f32>(max(high - low, vec2<i32>(1))) * terrain.origin_and_spacing.z;
    let east = terrain_height_at(vec2<i32>(high.x, sample.y)) - terrain_height_at(vec2<i32>(low.x, sample.y));
    let north = terrain_height_at(vec2<i32>(sample.x, high.y)) - terrain_height_at(vec2<i32>(sample.x, low.y));
    return vec3<f32>(-east / run.x, -north / run.y, 1.0);
}

// Terrain is lit from the full-resolution heightfield at every pixel, so a chunk drawn
// with coarser triangles keeps the lighting detail of the finest one; the vertex normal
// of a coarse chunk only describes its own facets. Skirts keep their vertical normal.
fn terrain_pixel_normal(world_xy: vec2<f32>, skirt_axis: vec2<f32>, interpolated: vec3<f32>) -> vec3<f32> {
    if any(skirt_axis > vec2<f32>(0.0)) { return normalize(interpolated); }
    let grid = world_to_grid(world_xy.x, world_xy.y);
    let base = vec2<i32>(floor(grid));
    let weight = grid - floor(grid);
    let south = mix(terrain_sample_normal(base), terrain_sample_normal(base + vec2<i32>(1, 0)), weight.x);
    let north = mix(terrain_sample_normal(base + vec2<i32>(0, 1)), terrain_sample_normal(base + vec2<i32>(1, 1)), weight.x);
    return normalize(mix(south, north, weight.y));
}

// Which side wall of its chunk a vertex belongs to: the vertices past the chunk's grid of
// samples are its skirts, west and east walls facing along x and south and north walls along y.
fn terrain_skirt_axis(plane_index: u32, vertex_index: u32) -> vec2<f32> {
    let descriptor = terrain_plane_data[3] + plane_index * 8u;
    let width = terrain_plane_data[descriptor + 5u];
    let height = terrain_plane_data[descriptor + 6u];
    if vertex_index < width * height {
        return vec2<f32>(0.0);
    }
    let edge_vertex = vertex_index - width * height;
    let south = 2u * (width - 1u);
    let east = south + 2u * (height - 1u);
    let north = east + south;
    return select(vec2<f32>(0.0, 1.0), vec2<f32>(1.0, 0.0),
        (edge_vertex >= south && edge_vertex < east) || edge_vertex >= north);
}
