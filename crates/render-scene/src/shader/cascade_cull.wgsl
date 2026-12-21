struct BoxBounds {
    minimum: vec4<f32>,
    maximum: vec4<f32>,
};

struct Group {
    first: u32,
    count: u32,
    first_instance: u32,
    owner: u32,
};

struct Parameters {
    value: mat4x4<f32>,
    counts: vec4<u32>,
};

@group(0) @binding(0) var<storage, read> instances: array<u32>;
@group(0) @binding(1) var<storage, read> bounds: array<BoxBounds>;
@group(0) @binding(2) var<storage, read> groups: array<Group>;
@group(0) @binding(3) var<uniform> parameters: Parameters;
@group(0) @binding(4) var<storage, read_write> arguments: array<atomic<u32>>;
@group(0) @binding(5) var<storage, read_write> culled: array<u32>;

fn outside_plane(bounds: BoxBounds, plane: u32) -> bool {
    var all_outside = true;
    for (var corner = 0u; corner < 8u; corner += 1u) {
        let point = vec4<f32>(
            select(bounds.minimum.x, bounds.maximum.x, (corner & 1u) != 0u),
            select(bounds.minimum.y, bounds.maximum.y, (corner & 2u) != 0u),
            select(bounds.minimum.z, bounds.maximum.z, (corner & 4u) != 0u),
            1.0,
        );
        let clip = parameters.value * point;
        var outside = false;
        switch plane {
            case 0u: { outside = clip.x < -clip.w; }
            case 1u: { outside = clip.x > clip.w; }
            case 2u: { outside = clip.y < -clip.w; }
            case 3u: { outside = clip.y > clip.w; }
            default: { outside = clip.z > clip.w; }
        }
        all_outside = all_outside && outside;
    }
    return all_outside;
}

@compute @workgroup_size(64)
fn cull_cascade(@builtin(global_invocation_id) invocation: vec3<u32>) {
    let index = invocation.x;
    if (index >= parameters.counts.x) { return; }
    var record = 0xffffffffu;
    for (var candidate = 0u; candidate < parameters.counts.y; candidate += 1u) {
        let group = groups[candidate];
        if (index >= group.first && index < group.first + group.count) {
            record = candidate;
            break;
        }
    }
    if (record == 0xffffffffu) { return; }
    let box = bounds[index];
    for (var plane = 0u; plane < 5u; plane += 1u) {
        if (outside_plane(box, plane)) { return; }
    }
    // Every record of the group draws the same culled range, so a survivor increments
    // the count of each record the group owns, not only of the first one. The records
    // of one group are contiguous and share the group's owner; the instance is copied
    // once, at the owner's slot.
    let owner = groups[record].owner;
    let slot = atomicAdd(&arguments[owner * 5u + 1u], 1u);
    var following = owner + 1u;
    while (following < parameters.counts.y && groups[following].owner == owner) {
        atomicAdd(&arguments[following * 5u + 1u], 1u);
        following += 1u;
    }
    let destination = groups[owner].first_instance + slot;
    for (var word = 0u; word < 24u; word += 1u) {
        culled[destination * 24u + word] = instances[index * 24u + word];
    }
}
