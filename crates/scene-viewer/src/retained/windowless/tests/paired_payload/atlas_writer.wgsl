@vertex
fn vs_main(@builtin(vertex_index) index: u32) -> @builtin(position) vec4f {
    let clip = array(vec2f(-1.0, -1.0), vec2f(3.0, -1.0), vec2f(-1.0, 3.0));
    return vec4f(clip[index], 0.0, 1.0);
}

fn from_srgb(bytes: vec3f) -> vec3f {
    let s = bytes / 255.0;
    return select(s / 12.92, pow((s + 0.055) / 1.055, vec3f(2.4)), s > vec3f(0.04045));
}

@fragment
fn fs_main(@builtin(position) center: vec4f) -> @location(0) vec4f {
    let xy = vec2u(center.xy);
    var bytes = vec3f(13.0, 37.0, 73.0);
    // Fragment positions use physical top-first rows; the layer quad will sample bottom-first.
    if xy.x >= 1u && xy.x < 3u && xy.y >= 5u && xy.y < 7u {
        let colors = array(vec3f(255.0, 0.0, 0.0), vec3f(0.0, 255.0, 0.0),
                           vec3f(0.0, 0.0, 255.0), vec3f(255.0, 255.0, 0.0));
        bytes = colors[(xy.y - 5u) * 2u + (xy.x - 1u)];
    } else if xy.x >= 5u && xy.x < 7u && xy.y >= 2u && xy.y < 4u {
        let colors = array(vec3f(0.0, 255.0, 255.0), vec3f(255.0, 0.0, 255.0),
                           vec3f(255.0, 255.0, 255.0), vec3f(128.0, 64.0, 32.0));
        bytes = colors[(xy.y - 2u) * 2u + (xy.x - 5u)];
    }
    return vec4f(from_srgb(bytes), 1.0);
}
