@group(3) @binding(0) var ui_blurred: texture_2d<f32>;
@group(3) @binding(1) var ui_blur_sampler: sampler;

@vertex
fn vs_ui_blur(vertex: VertexInput, tint: InstanceTint, @location(12) corner_color: vec4<f32>) -> UiOverlayVertex {
    return ui_overlay_vertex(vertex, tint.tint * corner_color);
}

@fragment
fn fs_ui_blur(input: UiOverlayVertex) -> @location(0) vec4<f32> {
    let screen_uv = input.position.xy / vec2<f32>(UI_WIDTH, UI_HEIGHT);
    let background = textureSample(ui_blurred, ui_blur_sampler, screen_uv).rgb;
    let coverage = textureSample(albedo_texture, material_sampler, input.uv).a;
    let tinted = background * input.tint.rgb;
    let luminance = dot(tinted, vec3<f32>(0.2126, 0.7152, 0.0722));
    var colour = mix(tinted, vec3<f32>(luminance), ui_distance.desaturation);
    if ui_distance.gamma != 1.0 {
        colour = pow(max(colour, vec3<f32>(0.0)), vec3<f32>(ui_distance.gamma));
    }
    let alpha = coverage * input.tint.a;
    return vec4<f32>(colour * alpha, alpha);
}
