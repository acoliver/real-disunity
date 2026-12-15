@vertex fn vertex(@builtin(vertex_index) i: u32) -> @builtin(position) vec4<f32> {
    return vec4<f32>(f32((i << 1u) & 2u) * 2.0 - 1.0, f32(i & 2u) * 2.0 - 1.0, 0.0, 1.0);
}
@fragment fn fragment(@builtin(position) p: vec4<f32>) -> @location(0) vec4<f32> {
    let q = floor(p.xy);
    return vec4<f32>(q.x / 32.0, q.y / 32.0, (q.x + q.y) / 64.0, (q.y + 1.0) / 32.0);
}
