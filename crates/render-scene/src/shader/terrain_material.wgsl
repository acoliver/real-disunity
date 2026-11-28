// Generic terrain coverage filtering and normalized metallic-roughness blending, over the
// surface declarations of terrain_surface.wgsl, with the screen footprint its gradients use. A
// game pass that shades the lent chunks binds the lent terrain material at group 1, bindings 1
// to 5, and calls terrain_quad_footprint and blend_surfaces as the stock fragment does.

// Evaluate the same adjacent pixel pair on both lanes of a 2x2 quad. Solving
// for displacement avoids subtracting two kilometre-scale world positions.
fn terrain_quad_footprint(fragment: vec4<f32>, axis: vec2<f32>, normal: vec3<f32>) -> vec2<f32> {
    let size = frame.raster_viewport.xy;
    let lane = dot(vec2<f32>(vec2<u32>(fragment.xy) & vec2<u32>(1u)), axis);
    let direction = 1.0 - 2.0 * lane;
    let delta = axis * vec2<f32>(2.0 / size.x, -2.0 / size.y) * direction;
    let ndc = vec2<f32>(fragment.x / size.x * 2.0 - 1.0, 1.0 - fragment.y / size.y * 2.0) + delta;
    let rows = transpose(frame.view_projection);
    let x = rows[0].xyz - ndc.x * rows[3].xyz;
    let y = rows[1].xyz - ndc.y * rows[3].xyz;
    let tangent_x = cross(y, normal);
    let tangent_y = cross(normal, x);
    let determinant = dot(x, tangent_x);
    let floor = length(cross(x, y)) * length(normal) * 1e-5;
    let safe = select(-1.0, 1.0, determinant >= 0.0) * max(abs(determinant), floor);
    let displacement = (delta.x * tangent_x + delta.y * tangent_y) / (fragment.w * safe);
    return clamp(displacement.xy * direction, vec2<f32>(-1e4), vec2<f32>(1e4));
}

// A point of a terrain chunk as its rasterised fragment sees it: the pixel's position, depth and
// reciprocal clip w, its interpolated scene position and vertex normal, and its chunk's plane
// index and skirt axis.
struct TerrainPoint {
    clip_position: vec4<f32>,
    world_position: vec3<f32>,
    world_normal: vec3<f32>,
    plane_index: u32,
    skirt_axis: vec2<f32>,
}

// A terrain point's material before projected decals.
struct TerrainPointMaterial {
    // The unit normal of the triangle plane the point lies on, which the forward receiver
    // derivatives follow. The pixel's smooth heightfield normal differs from it.
    facet: vec3<f32>,
    // The pixel's heightfield normal, which the normal map perturbs and decals project along.
    geometric: vec3<f32>,
    albedo: vec3<f32>,
    normal: vec3<f32>,
    roughness: f32,
    metalness: f32,
}

// The material the stock terrain lights a point with, before projected decals: the surfaces
// blended around it with gradients from its screen footprint on its triangle's plane, and their
// normal applied in the frame of the heightfield normal.
fn terrain_point_material(input: TerrainPoint) -> TerrainPointMaterial {
    let world_xy = input.world_position.xy;
    let footprint_normal = normalize(terrain_face_normal(input.world_position.xy, input.plane_index, input.skirt_axis));
    let world_xy_dx = terrain_quad_footprint(input.clip_position, vec2<f32>(1.0, 0.0), footprint_normal);
    let world_xy_dy = terrain_quad_footprint(input.clip_position, vec2<f32>(0.0, 1.0), footprint_normal);

    let grid = world_to_grid(world_xy.x, world_xy.y);
    let centre_surface = read_surface_at(i32(round(grid.x)), i32(round(grid.y)));

    let blended = blend_surfaces(grid, world_xy, world_xy_dx, world_xy_dy, centre_surface);

    // Layer normals have already been unrotated into the shared east/north
    // frame before blending or page storage. Follow east along the heightfield;
    // the right-handed bitangent then follows north on flat ground.
    let geometric = terrain_pixel_normal(world_xy, input.skirt_axis, input.world_normal);
    let tangent = normalize(vec3<f32>(geometric.z, 0.0, -geometric.x));
    let bitangent = cross(geometric, tangent);
    let strength = bitcast<f32>(terrain.surfaces[0].normal_strength_bits ^ 0x3f800000u);
    var normal = geometric;
    if strength != 0.0 {
        normal = normalize(
            (tangent * blended.normal.x + bitangent * blended.normal.y) * strength
                + geometric * blended.normal.z,
        );
    }

    return TerrainPointMaterial(footprint_normal, geometric,
        blended.albedo, normal, blended.roughness, blended.metalness);
}

// Unfilterable by design. This texture holds identifiers, not quantities:
// filtering between surfaces 7 and 84 would produce 45, naming an unrelated
// material that may not even be bound. The blending belongs between the masks
// those identifiers select, which is what the rest of this file does.
@group(1) @binding(1) var type_grid: texture_2d<u32>;

@group(1) @binding(2) var albedo_array: texture_2d_array<f32>;
@group(1) @binding(3) var normal_array: texture_2d_array<f32>;
@group(1) @binding(4) var rough_metal_array: texture_2d_array<f32>;
@group(1) @binding(5) var terrain_sampler: sampler;


// Reads the surface index at integer grid coordinates, clamping to the edge.
// Out-of-range reads take the border surface rather than a default, so the
// blend at the world's edge is the edge material continuing outward instead of
// an abrupt seam against whatever surface zero happens to be.
fn read_surface_at(column: i32, row: i32) -> u32 {
    let dimensions = terrain.dimensions_and_count;
    let clamped_column = clamp(column, 0, i32(dimensions.x) - 1);
    let clamped_row = clamp(row, 0, i32(dimensions.y) - 1);
    return textureLoad(type_grid, vec2<i32>(clamped_column, clamped_row), 0).r;
}

// Bilinear equality mask for one surface: the fraction of the four texels
// bracketing this point that name it, weighted by proximity.
//
// The half-texel shift makes the four integer reads the texels whose centres
// bracket the requested coordinate, which is what a hardware bilinear fetch
// would have sampled. Without it the mask is offset by half a cell and every
// boundary sits half a texel from where the grid puts it.
fn surface_mask_point(surface: u32, grid: vec2<f32>) -> f32 {
    let g = grid - vec2<f32>(0.5, 0.5);
    let column = i32(floor(g.x));
    let row = i32(floor(g.y));
    let fraction = g - vec2<f32>(f32(column), f32(row));

    let m00 = select(0.0, 1.0, read_surface_at(column, row) == surface);
    let m10 = select(0.0, 1.0, read_surface_at(column + 1, row) == surface);
    let m01 = select(0.0, 1.0, read_surface_at(column, row + 1) == surface);
    let m11 = select(0.0, 1.0, read_surface_at(column + 1, row + 1) == surface);

    return mix(
        mix(m00, m10, fraction.x),
        mix(m01, m11, fraction.x),
        fraction.y,
    );
}

// A separable 3x3 tent filter: weights [1, 2, 1] on each axis.
// Each surface owns the sampling radius in grid texels. Zero bypasses blur.
fn surface_mask(surface: u32, grid: vec2<f32>) -> f32 {
    let radius = terrain.surfaces[surface].tint_and_blur.w;
    if radius <= 0.0 {
        return surface_mask_point(surface, grid);
    }
    var weighted = 0.0;
    for (var y: i32 = -1; y <= 1; y = y + 1) {
        for (var x: i32 = -1; x <= 1; x = x + 1) {
            let weight = f32((2 - abs(x)) * (2 - abs(y)));
            let offset = vec2<f32>(f32(x), f32(y)) * radius;
            weighted += surface_mask_point(surface, grid + offset) * weight;
        }
    }
    return weighted / 16.0;
}

fn rotate(v: vec2<f32>, cosine: f32, sine: f32) -> vec2<f32> {
    return vec2<f32>(
        v.x * cosine - v.y * sine,
        v.x * sine + v.y * cosine,
    );
}

struct SurfaceSample {
    albedo: vec3<f32>,
    normal: vec3<f32>,
    roughness: f32,
    metalness: f32,
}

// Samples one surface's palette layer at this fragment.
//
// The UV is the world position rotated about the world origin - not about the
// centre of a tile - and then scaled into tiles. Rotating about a tile centre
// would be the intuitive reading and is wrong: it would make the rotation a
// per-tile shuffle instead of a single rotation of the whole material field,
// and adjacent tiles would no longer line up.
//
// The gradients arrive from the caller already computed. They cannot be taken
// here: this runs inside a loop whose trip count depends on which surfaces meet
// at the fragment, so it is non-uniform control flow, where derivative
// operations are undefined. Rotating the caller's uniform gradients per surface
// reproduces what an implicit-derivative sample would have selected without ever
// asking for a derivative in a place that cannot supply one.
fn sample_surface(
    surface: u32,
    world_xy: vec2<f32>,
    world_xy_dx: vec2<f32>,
    world_xy_dy: vec2<f32>,
) -> SurfaceSample {
    let record = terrain.surfaces[surface];
    let cosine = record.rotation_and_layer.x;
    let sine = record.rotation_and_layer.y;
    let layer = i32(record.rotation_and_layer.z);
    let uv_scale = terrain.origin_and_spacing.w;

    let uv = rotate(world_xy, cosine, sine) * uv_scale;
    let gradient_scale = exp2(frame.lighting_options.w);
    let uv_dx = rotate(world_xy_dx, cosine, sine) * uv_scale * gradient_scale;
    let uv_dy = rotate(world_xy_dy, cosine, sine) * uv_scale * gradient_scale;

    let albedo_sample = textureSampleGrad(albedo_array, terrain_sampler, uv, layer, uv_dx, uv_dy);
    let normal_sample = textureSampleGrad(normal_array, terrain_sampler, uv, layer, uv_dx, uv_dy);
    let rough_metal = textureSampleGrad(rough_metal_array, terrain_sampler, uv, layer, uv_dx, uv_dy);

    // BC5 stores two channels; sampling .b would return zero and lay every
    // normal flat into the tangent plane, so Z is reconstructed from the
    // unit-length constraint exactly as the environment shader does.
    let normal_xy = normal_sample.rg * 2.0 - 1.0;
    let normal_z = sqrt(max(0.0, 1.0 - dot(normal_xy, normal_xy)));

    var sample: SurfaceSample;
    sample.albedo = albedo_sample.rgb * record.tint_and_blur.rgb;
    sample.normal = vec3<f32>(rotate(normal_xy, cosine, -sine), normal_z);
    sample.roughness = rough_metal.g;
    sample.metalness = rough_metal.b;
    return sample;
}

struct BlendAccumulator {
    albedo: vec3<f32>,
    normal: vec3<f32>,
    roughness: f32,
    metalness: f32,
    strength_so_far: f32,
    any_contributed: bool,
}

fn blend_surface(
    accumulator: ptr<function, BlendAccumulator>,
    surface: u32,
    grid: vec2<f32>,
    world_xy: vec2<f32>,
    world_xy_dx: vec2<f32>,
    world_xy_dy: vec2<f32>,
) {
    let strength = surface_mask(surface, grid);
    if strength <= 0.0 {
        return;
    }
    let sample = sample_surface(surface, world_xy, world_xy_dx, world_xy_dy);
    (*accumulator).albedo += sample.albedo * strength;
    (*accumulator).normal += sample.normal * strength;
    (*accumulator).roughness += sample.roughness * strength;
    (*accumulator).metalness += sample.metalness * strength;
    (*accumulator).strength_so_far += strength;
    (*accumulator).any_contributed = true;
}

struct BlendedSurface {
    albedo: vec3<f32>,
    normal: vec3<f32>,
    roughness: f32,
    metalness: f32,
}

// Normalize the accumulated surface weights once, independent of palette order.
fn blend_surfaces(
    grid: vec2<f32>,
    world_xy: vec2<f32>,
    world_xy_dx: vec2<f32>,
    world_xy_dy: vec2<f32>,
    centre_surface: u32,
) -> BlendedSurface {
    var accumulator: BlendAccumulator;
    accumulator.albedo = vec3<f32>(0.0);
    accumulator.normal = vec3<f32>(0.0);
    accumulator.roughness = 0.0;
    accumulator.metalness = 0.0;
    accumulator.strength_so_far = 0.0;
    accumulator.any_contributed = false;

    let count = terrain.dimensions_and_count.z;
    for (var surface: u32 = 0u; surface < count; surface = surface + 1u) {
        blend_surface(
            &accumulator,
            surface,
            grid,
            world_xy,
            world_xy_dx,
            world_xy_dy,
        );
    }

    var result: BlendedSurface;
    if accumulator.any_contributed {
        result.albedo = accumulator.albedo / accumulator.strength_so_far;
        result.normal = normalize(accumulator.normal);
        result.roughness = accumulator.roughness / accumulator.strength_so_far;
        result.metalness = accumulator.metalness / accumulator.strength_so_far;
        return result;
    }

    // Different per-surface radii can leave a coverage gap; retain the local material.
    let sample = sample_surface(centre_surface, world_xy, world_xy_dx, world_xy_dy);
    result.albedo = sample.albedo;
    result.normal = sample.normal;
    result.roughness = sample.roughness;
    result.metalness = sample.metalness;
    return result;
}

