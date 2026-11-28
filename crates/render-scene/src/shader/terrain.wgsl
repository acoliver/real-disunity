// The terrain pipeline: its vertex stage, the footprint solve its material gradients use, and
// the fragment entry, over terrain_surface.wgsl and terrain_material.wgsl.

struct TerrainVertexInput {
    @location(0) position: vec3<f32>,
    @location(1) normal: vec3<f32>,
    @location(2) texcoord: vec2<f32>,
}

struct TerrainInstanceInput {
    @location(3) model_column_0: vec4<f32>,
    @location(4) model_column_1: vec4<f32>,
    @location(5) model_column_2: vec4<f32>,
    @location(6) model_column_3: vec4<f32>,
    @location(10) plane_index: vec4<f32>,
}

struct TerrainVertexOutput {
    @invariant @builtin(position) clip_position: vec4<f32>,
    @location(0) world_position: vec3<f32>,
    @location(1) world_normal: vec3<f32>,
    @location(2) @interpolate(flat) plane_index: u32,
    @location(3) skirt_axis: vec2<f32>,
}

// Terrain shares the environment's vertex and instance layout so that one
// buffer packing serves both paths. The instance is the identity placement: the
// heightfield is authored in scene space already, and giving it a transform
// would introduce a second place where terrain could be positioned.
@vertex
fn vs_terrain(
    vertex: TerrainVertexInput,
    instance: TerrainInstanceInput,
    @builtin(vertex_index) vertex_index: u32,
) -> TerrainVertexOutput {
    let model = mat4x4<f32>(
        instance.model_column_0,
        instance.model_column_1,
        instance.model_column_2,
        instance.model_column_3,
    );
    let world_position = (model * vec4<f32>(vertex.position, 1.0)).xyz;

    var out: TerrainVertexOutput;
    out.clip_position = frame.view_projection * vec4<f32>(world_position, 1.0);
    out.world_position = world_position;
    out.plane_index = u32(instance.plane_index.x) | (u32(instance.plane_index.y) << 16u);
    out.skirt_axis = terrain_skirt_axis(out.plane_index, vertex_index);
    out.world_normal = normalize(
        mat3x3<f32>(model[0].xyz, model[1].xyz, model[2].xyz) * vertex.normal,
    );
    return out;
}


// A terrain fragment's material after projected decals: the values the forward path lights.
struct TerrainMaterial {
    // The unit normal of the triangle plane the fragment rasterises on, which the forward
    // receiver derivatives follow. The pixel's smooth heightfield normal differs from it.
    facet: vec3<f32>,
    projected: SceneDecalSurface,
}

fn terrain_material(input: TerrainVertexOutput) -> TerrainMaterial {
    let point = terrain_point_material(TerrainPoint(input.clip_position, input.world_position,
        input.world_normal, input.plane_index, input.skirt_axis));
    let projected = scene_project_decals(input.world_position, point.geometric, 2u,
        point.albedo, vec2<f32>(point.roughness, point.metalness), point.normal);
    return TerrainMaterial(point.facet, projected);
}

@fragment
fn fs_terrain(input: TerrainVertexOutput) -> @location(0) vec4<f32> {
    let projected = terrain_material(input).projected;
    // Terrain has neither an ambient occlusion map nor a screen-space
    // occlusion pass, so its ambient contribution remains unoccluded.
    let lighting = scene_surface_lighting(
        input.world_position,
        projected.normal,
        projected.albedo,
        vec3<f32>(projected.properties, 1.0), DIELECTRIC_F0,
    );

    let colour = lighting.color;
    // Terrain has no emissive term, so its total outgoing radiance is exactly
    // what surface_lighting returned; exposure still goes through the shared
    // function so terrain and the props standing on it cannot drift apart.
    return vec4<f32>(apply_exposure(apply_height_fog(colour, input.world_position)), 1.0);
}
