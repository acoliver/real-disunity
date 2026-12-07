struct Camera {
    world_to_clip: mat4x4<f32>,
    clip_to_view: mat4x4<f32>,
}

@group(0) @binding(0) var<uniform> camera: Camera;
@group(0) @binding(1) var scene_depth: DEPTH_TYPE;

struct Varyings {
    @builtin(position) position: vec4<f32>,
    @location(0) color: vec4<f32>,
    @location(1) @interpolate(flat) fade_m: f32,
}

fn srgb_to_linear(rgb: vec3<f32>) -> vec3<f32> {
    return select(pow((rgb + 0.055) / 1.055, vec3<f32>(2.4)), rgb / 12.92, rgb <= vec3<f32>(0.04045));
}

@vertex fn vs(
    @location(0) world: vec3<f32>,
    @location(1) color: vec4<f32>,
    @location(2) uv: vec2<f32>,
    @location(3) fade_m: f32,
) -> Varyings {
    return Varyings(camera.world_to_clip * vec4<f32>(world, 1.0), vec4<f32>(srgb_to_linear(color.rgb), color.a), fade_m);
}

fn view_z(ndc: vec2<f32>, depth: f32) -> f32 {
    let view = camera.clip_to_view * vec4<f32>(ndc, depth, 1.0);
    return view.z / view.w;
}

@fragment fn fs(input: Varyings SAMPLE_PARAM) -> @location(0) vec4<f32> {
    var alpha = input.color.a;
    if input.fade_m > 0.0 {
        let depth = textureLoad(scene_depth, vec2<i32>(input.position.xy), SAMPLE_ARG);
        if depth < input.position.z {
            let uv = input.position.xy / vec2<f32>(textureDimensions(scene_depth));
            let ndc = uv * vec2<f32>(2.0, -2.0) + vec2<f32>(-1.0, 1.0);
            let behind = view_z(ndc, depth) - view_z(ndc, input.position.z);
            alpha *= 1.0 - clamp(behind / input.fade_m, 0.0, 1.0);
        }
    }
    return vec4<f32>(input.color.rgb, alpha);
}
