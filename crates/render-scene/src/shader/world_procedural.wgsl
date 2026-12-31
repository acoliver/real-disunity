struct Camera {
    world_to_clip: mat4x4<f32>,
    clip_to_view: mat4x4<f32>,
}

struct DrawParameters { values: array<vec4<f32>, 2> }
const MATERIAL_CELL_GRID: f32 = 1.0;
const MATERIAL_EDGE_GLOW: f32 = 2.0;

@group(0) @binding(0) var<uniform> camera: Camera;
@group(0) @binding(1) var scene_depth: DEPTH_TYPE;
@group(0) @binding(2) var<storage, read> parameters: array<DrawParameters>;

struct Varyings {
    @builtin(position) position: vec4<f32>,
    @location(0) color: vec4<f32>,
    @location(1) uv: vec2<f32>,
    @location(2) world: vec2<f32>,
    @location(3) @interpolate(flat) draw_index: u32,
    @location(4) linear_rgb: vec3<f32>,
}

fn srgb_to_linear(rgb: vec3<f32>) -> vec3<f32> {
    return select(
        pow((rgb + 0.055) / 1.055, vec3<f32>(2.4)),
        rgb / 12.92,
        rgb <= vec3<f32>(0.04045),
    );
}

@vertex
fn vs(
    @location(0) world: vec3<f32>,
    @location(1) color: vec4<f32>,
    @location(2) uv: vec2<f32>,
    @builtin(instance_index) draw_index: u32,
) -> Varyings {
    return Varyings(
        camera.world_to_clip * vec4<f32>(world, 1.0),
        vec4<f32>(srgb_to_linear(color.rgb), color.a),
        uv,
        world.xy,
        draw_index,
        color.rgb,
    );
}

fn view_z(ndc: vec2<f32>, depth: f32) -> f32 {
    let view = camera.clip_to_view * vec4<f32>(ndc, depth, 1.0);
    return view.z / view.w;
}

fn stripe(position: f32, width: f32, thickness: f32, scale: f32) -> f32 {
    let w = width * scale;
    let x0 = position * scale + (w - thickness) * -0.5;
    let x1 = x0 + w;
    let i0 = thickness * floor(x0) + min(fract(x0), thickness);
    let i1 = thickness * floor(x1) + min(fract(x1), thickness);
    return clamp((i1 - i0) / w, 0.0, 1.0);
}

@fragment fn fs(input: Varyings SAMPLE_PARAM) -> @location(0) vec4<f32> {
    let p = parameters[input.draw_index].values;
    let fade_distance = p[0].x;
    var alpha = input.color.a;
    let kind = p[0].y;
    let uv_width = fwidth(input.uv);
    let world_width = max(fwidth(input.world), vec2<f32>(0.000005));
    var rgb = input.color.rgb;
    // The grid and ring materials take their vertex colour bytes as linear values.
    if kind == MATERIAL_CELL_GRID || kind == MATERIAL_EDGE_GLOW {
        rgb = input.linear_rgb;
    }
    var fade = 1.0;
    if fade_distance > 0.0 {
        let depth = textureLoad(scene_depth, vec2<i32>(input.position.xy), SAMPLE_ARG);
        if depth < input.position.z {
            let uv = input.position.xy / vec2<f32>(textureDimensions(scene_depth));
            let ndc = uv * vec2<f32>(2.0, -2.0) + vec2<f32>(-1.0, 1.0);
            let behind = view_z(ndc, depth) - view_z(ndc, input.position.z);
            fade = 1.0 - clamp(behind / fade_distance, 0.0, 1.0);
        }
    }
    if kind == MATERIAL_CELL_GRID {
        let glow_opacity = p[0].z;
        let falloff = p[0].w;
        let feather = p[1].x;
        let thickness = p[1].y;
        let spacing = p[1].z;
        let offset = p[1].w;
        let width = world_width;
        var glow = 0.0;
        for (var i = -2; i <= 2; i += 1) {
            for (var j = -2; j <= 2; j += 1) {
                let diff = abs((input.uv + uv_width / 4.0 * vec2<f32>(f32(i), f32(j))) * 2.0 - 1.0);
                let rounded = pow(pow(diff.x, feather) + pow(diff.y, feather), 1.0 / feather);
                glow += pow(clamp(rounded, 0.0, 1.0), falloff) * glow_opacity;
            }
        }
        glow /= 25.0;
        let line = max(
            stripe(input.world.x + offset, width.x, thickness / spacing, 1.0 / spacing),
            stripe(input.world.y + offset, width.y, thickness / spacing, 1.0 / spacing),
        );
        rgb = mix(rgb, vec3<f32>(1.0), line);
        alpha *= 4.0 * mix(glow, 1.0, line);
    } else if kind == MATERIAL_EDGE_GLOW {
        let opacity = p[0].z;
        let thickness = p[0].w;
        let line_opacity = p[1].x;
        let width = max(uv_width.x, 0.000005);
        let line = stripe(1.0 - input.uv.x, width, thickness, 0.5);
        alpha = mix(
            input.color.a * opacity * pow(input.uv.x / (1.0 - thickness), 3.0),
            line_opacity,
            line,
        );
        rgb = mix(rgb, vec3<f32>(1.0), line * 0.5);
    }
    return vec4<f32>(rgb, clamp(alpha * fade, 0.0, 1.0));
}
