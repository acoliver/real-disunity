@group(0) @binding(0) var source: texture_2d<f32>;

@vertex fn vs(@builtin(vertex_index) index: u32) -> @builtin(position) vec4<f32> {
    let corner = vec2<f32>(f32((index << 1u) & 2u), f32(index & 2u));
    return vec4<f32>(corner * 2.0 - 1.0, 0.0, 1.0);
}

fn sample_at(pixel: vec2<i32>, du: i32, dv: i32) -> vec4<f32> {
    let size = textureDimensions(source);
    return textureLoad(source, clamp(pixel + vec2<i32>(du, dv), vec2<i32>(0, 0), vec2<i32>(size) - 1), 0);
}

@fragment fn fs(@builtin(position) position: vec4<f32>) -> @location(0) vec4<f32> {
    let pixel = PIXEL_COORDINATE;
    let rgb = sample_at(pixel, 0, 0).rgb
        + sample_at(pixel, 1, 0).rgb
        + sample_at(pixel, 0, 1).rgb
        + sample_at(pixel, 1, 1).rgb;
    return vec4<f32>(rgb * 0.25, 1.0);
}
