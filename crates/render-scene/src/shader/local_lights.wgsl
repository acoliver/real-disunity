struct SceneLocalLight {
    position_range: vec4<f32>,
    radiance_decay: vec4<f32>,
    direction_outer_chord: vec4<f32>,
    spot_specular: vec3<f32>,
    mask: u32,
}

// Three independent axes of 32 bins, each holding a 256-bit candidate set.
struct SceneLocalLights {
    origin: vec3<f32>,
    words: u32,
    scale: vec3<f32>,
    _pad: u32,
    bins: array<u32, 768>,
    lights: array<SceneLocalLight>,
}
@group(0) @binding(10) var<storage, read> scene_local_lights: SceneLocalLights;

struct SceneLocalSurface {
    position: vec3<f32>,
    normal: vec3<f32>,
    view: vec3<f32>,
    diffuse: vec3<f32>,
    f0: vec3<f32>,
    roughness: f32,
    no_v: f32,
}

fn scene_one_local_light(surface: SceneLocalSurface, light: SceneLocalLight, receiver_mask: u32) -> vec3<f32> {
    if (receiver_mask & light.mask) == 0u { return vec3<f32>(0.0); }
    let delta = light.position_range.xyz - surface.position;
    let distance = length(delta);
    if distance >= light.position_range.w || distance == 0.0 { return vec3<f32>(0.0); }
    let toward = delta / distance;
    let no_l = clamp(dot(surface.normal, toward), 0.0, 1.0);
    if no_l == 0.0 { return vec3<f32>(0.0); }
    var angular = 1.0;
    if light.spot_specular.y > 0.0 {
        let chord = length(light.direction_outer_chord.xyz + toward);
        let cone = clamp((light.direction_outer_chord.w - chord) * light.spot_specular.x, 0.0, 1.0);
        if cone == 0.0 { return vec3<f32>(0.0); }
        angular = pow(cone, light.spot_specular.y);
    }
    let ratio = distance / light.position_range.w;
    let ratio2 = ratio * ratio;
    let window_weight = max(1.0 - ratio2 * ratio2, 0.0);
    let attenuation = window_weight * window_weight * pow(max(distance, 0.0001), -light.radiance_decay.w);
    let h = surface.view + toward;
    let half_vector = h / max(length(h), 1e-8);
    let no_h = clamp(dot(surface.normal, half_vector), 0.0, 1.0);
    let vo_h = clamp(dot(surface.view, half_vector), 0.0, 1.0);
    let fresnel = fresnel_schlick(vo_h, surface.f0);
    let diffuse = scene_direct_diffuse_brdf(surface.diffuse, fresnel);
    let specular = scene_specular_brdf(vec4<f32>(surface.no_v, no_l, no_h, vo_h), surface.roughness, fresnel);
    // A future local shadow term multiplies this light's incident radiance here.
    return (diffuse + specular * light.spot_specular.z) * light.radiance_decay.xyz * (attenuation * angular * no_l);
}

fn scene_local_radiance(position: vec3<f32>, normal: vec3<f32>, albedo: vec3<f32>, properties: vec2<f32>, mask: u32) -> vec3<f32> {
    let words = scene_local_lights.words;
    if words == 0u || mask == 0u || frame.grading.y != 0.0 { return vec3<f32>(0.0); }
    let index = vec3<u32>(clamp((position - scene_local_lights.origin) * scene_local_lights.scale, vec3<f32>(0.0), vec3<f32>(31.0)));
    let base = (index + vec3<u32>(0u, 32u, 64u)) * 8u;
    let to_eye = frame.camera_position.xyz - position;
    let view = to_eye / max(length(to_eye), 1e-8);
    let surface = SceneLocalSurface(position, normal, view, albedo * (1.0 - properties.y),
        scene_material_f0(albedo, properties.y, DIELECTRIC_F0), scene_roughness(properties.x),
        clamp(dot(normal, view), 1e-4, 1.0));
    var radiance = vec3<f32>(0.0);
    for (var word = 0u; word < words; word++) {
        var bits = scene_local_lights.bins[base.x + word] & scene_local_lights.bins[base.y + word] & scene_local_lights.bins[base.z + word];
        while bits != 0u {
            let bit = firstTrailingBit(bits);
            radiance += scene_one_local_light(surface, scene_local_lights.lights[word * 32u + bit], mask);
            bits &= bits - 1u;
        }
    }
    return radiance;
}
