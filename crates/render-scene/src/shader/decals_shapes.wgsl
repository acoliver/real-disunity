@group(0) @binding(7) var scene_decal_albedo_second: texture_2d_array<f32>;
@group(0) @binding(8) var scene_decal_normal_second: texture_2d_array<f32>;
@group(0) @binding(9) var scene_decal_surface_second: texture_2d_array<f32>;

fn scene_sample_decal_albedo(array_index: u32, uv: vec2<f32>, layer: i32, dx: vec2<f32>, dy: vec2<f32>) -> vec4<f32> {
    switch array_index {
        case 1u: { return textureSampleGrad(scene_decal_albedo_second, scene_decal_sampler, uv, layer, dx, dy); }
        default: { return textureSampleGrad(scene_decal_albedo, scene_decal_sampler, uv, layer, dx, dy); }
    }
}

fn scene_sample_decal_normal(array_index: u32, uv: vec2<f32>, layer: i32, dx: vec2<f32>, dy: vec2<f32>) -> vec4<f32> {
    switch array_index {
        case 1u: { return textureSampleGrad(scene_decal_normal_second, scene_decal_sampler, uv, layer, dx, dy); }
        default: { return textureSampleGrad(scene_decal_normal, scene_decal_sampler, uv, layer, dx, dy); }
    }
}

fn scene_sample_decal_surface(array_index: u32, uv: vec2<f32>, layer: i32, dx: vec2<f32>, dy: vec2<f32>) -> vec4<f32> {
    switch array_index {
        case 1u: { return textureSampleGrad(scene_decal_surface_second, scene_decal_sampler, uv, layer, dx, dy); }
        default: { return textureSampleGrad(scene_decal_surface, scene_decal_sampler, uv, layer, dx, dy); }
    }
}
