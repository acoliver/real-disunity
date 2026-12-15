override WIDTH: f32 = 32.0;
override HALF_EDGE: f32 = 0.0;
override TWO_IDS: bool = false;
@vertex fn vertex(@builtin(vertex_index) i: u32) -> @builtin(position) vec4<f32> {
    let corners = array<vec2<f32>, 6>(
        vec2<f32>(-0.5, -0.5), vec2<f32>(0.5, -0.5), vec2<f32>(0.5, 0.5),
        vec2<f32>(-0.5, -0.5), vec2<f32>(0.5, 0.5), vec2<f32>(-0.5, 0.5)
    );
    return vec4<f32>(corners[i] + vec2<f32>(2.0 * HALF_EDGE / WIDTH, 0.0), 0.0, 1.0);
}
@fragment fn fragment(@builtin(position) p: vec4<f32>) -> @location(0) u32 {
    return select(1u, 2u, TWO_IDS && p.x >= WIDTH * 0.5);
}
