override UI_WIDTH: f32;
override UI_HEIGHT: f32;
struct UiOverlayVertex {
    @builtin(position) position: vec4<f32>,
    @location(0) uv: vec2<f32>,
    @location(1) tint: vec4<f32>,
    @location(2) depth: f32,
}
struct UiDistanceStyle {
    spread: f32,
    radius: f32,
    mode: u32,
    // Nonzero when the texture holds colour multiplied by its alpha, as a layer atlas does.
    premultiplied: u32,
    desaturation: f32,
    gamma: f32,
    effect: vec4<f32>,
}
@group(2) @binding(0) var<uniform> ui_distance: UiDistanceStyle;
fn ui_srgb_to_linear(channel: f32) -> f32 {
    if channel <= 0.04045 {
        return channel / 12.92;
    }
    return pow((channel + 0.055) / 1.055, 2.4);
}
fn ui_colour_to_linear(colour: vec4<f32>) -> vec4<f32> {
    return vec4<f32>(
        ui_srgb_to_linear(colour.r),
        ui_srgb_to_linear(colour.g),
        ui_srgb_to_linear(colour.b),
        colour.a,
    );
}
UI_DEPTH_BINDINGS
fn ui_overlay_vertex(vertex: VertexInput, linear_tint: vec4<f32>) -> UiOverlayVertex {
    var out: UiOverlayVertex;
    out.position = vec4<f32>(vertex.position.xy * 2.0 / vec2<f32>(UI_WIDTH, UI_HEIGHT) - 1.0, 0.0, 1.0);
    out.depth = vertex.position.z;
    out.uv = vertex.texcoord;
    out.tint = linear_tint;
    return out;
}
@vertex
fn vs_ui_overlay(vertex: VertexInput, tint: InstanceTint, @location(12) corner_color: vec4<f32>) -> UiOverlayVertex {
    return ui_overlay_vertex(vertex, ui_colour_to_linear(tint.tint * corner_color));
}
fn distance_colour(alpha: f32, tint: vec4<f32>, gx: vec2<f32>, gy: vec2<f32>) -> vec4<f32> {
    // Geometric derivatives stay defined at medial axes and constant/saturated samples.
    let t = dot(gx, gx) + dot(gy, gy);
    let determinant = gx.x * gy.y - gx.y * gy.x;
    let sigma = sqrt(0.5 * (t + sqrt(max(t * t - 4.0 * determinant * determinant, 0.0))));
    let distance = (alpha - 0.5) * 2.0 * ui_distance.spread / sigma;
    let fill = smoothstep(-0.5, 0.5, distance);
    var effect = 0.0;
    if ui_distance.mode == 2u {
        effect = max(smoothstep(-ui_distance.radius - 0.5, -ui_distance.radius + 0.5, distance) - fill, 0.0);
    } else if ui_distance.mode == 3u {
        effect = smoothstep(-ui_distance.radius, 0.0, distance) * (1.0 - fill);
    }
    let opacity = tint.a * fill + ui_distance.effect.a * effect;
    let rgb = tint.rgb * tint.a * fill + ui_distance.effect.rgb * ui_distance.effect.a * effect;
    if opacity == 0.0 {
        return vec4<f32>(0.0);
    }
    return vec4<f32>(rgb / opacity, opacity);
}
@fragment
fn fs_ui_overlay(input: UiOverlayVertex) -> @location(0) vec4<f32> {
    var sample = textureSample(albedo_texture, material_sampler, input.uv);
    let layer = ui_distance.premultiplied != 0u;
    if layer && ui_distance.gamma != 1.0 {
        sample = vec4<f32>(sample.rgb / max(sample.a, 1.0e-6), sample.a);
    }
    let texel = input.uv * vec2<f32>(textureDimensions(albedo_texture));
    let gx = dpdx(texel);
    let gy = dpdy(texel);
    var colour = sample * input.tint;
    if ui_distance.mode != 0u {
        colour = distance_colour(sample.a, input.tint, gx, gy);
    } else if layer && ui_distance.gamma == 1.0 {
        colour = vec4<f32>(sample.rgb * input.tint.rgb * input.tint.a, sample.a * input.tint.a);
    }
    let luminance = dot(colour.rgb, vec3<f32>(0.2126, 0.7152, 0.0722));
    colour = vec4<f32>(mix(colour.rgb, vec3<f32>(luminance), ui_distance.desaturation), colour.a);
    if ui_distance.gamma != 1.0 {
        colour = vec4<f32>(pow(max(colour.rgb, vec3<f32>(0.0)), vec3<f32>(ui_distance.gamma)), colour.a);
    }
    if !layer || ui_distance.gamma != 1.0 || ui_distance.mode != 0u {
        colour = vec4<f32>(colour.rgb * colour.a, colour.a);
    }
    UI_DEPTH_TEST
    return colour;
}
// UI_STREAM_FRAGMENT
@group(3) @binding(0) var ui_luma: texture_2d<f32>;
@group(3) @binding(1) var ui_cb: texture_2d<f32>;
@group(3) @binding(2) var ui_cr: texture_2d<f32>;
@group(3) @binding(3) var ui_plane_sampler: sampler;

@fragment
fn fs_ui_stream(input: UiOverlayVertex) -> @location(0) vec4<f32> {
    let y = textureSample(ui_luma, ui_plane_sampler, input.uv).r;
    let cb = textureSample(ui_cb, ui_plane_sampler, input.uv).r - 0.5;
    let cr = textureSample(ui_cr, ui_plane_sampler, input.uv).r - 0.5;
    var rgb = clamp(vec3<f32>(y + 1.402 * cr, y - 0.714 * cr - 0.344 * cb, y + 1.772 * cb), vec3<f32>(0.0), vec3<f32>(1.0));
    if ui_distance.gamma != 1.0 {
        rgb = pow(rgb, vec3<f32>(ui_distance.gamma));
    }
    let luminance = dot(rgb, vec3<f32>(0.2126, 0.7152, 0.0722));
    rgb = mix(rgb, vec3<f32>(luminance), ui_distance.desaturation);
    return vec4<f32>(rgb * input.tint.rgb * input.tint.a, input.tint.a);
}
