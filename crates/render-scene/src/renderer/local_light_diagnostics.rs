use crate::draw::local_light_diagnostics::{HISTOGRAM_BINDING, HISTOGRAM_BYTES};
use crate::shader::rewrite::ShaderRewrite;

pub(crate) fn supported(device: &wgpu::Device, adapter: &wgpu::Adapter) -> bool {
    let limits = device.limits();
    limits.max_bindings_per_bind_group > HISTOGRAM_BINDING
        && limits.max_storage_buffers_per_shader_stage >= 2
        && adapter
            .get_downlevel_capabilities()
            .flags
            .contains(wgpu::DownlevelFlags::FRAGMENT_WRITABLE_STORAGE)
}

pub(super) fn frame_layout(device: &wgpu::Device) -> wgpu::BindGroupLayout {
    let mut entries = crate::upload::frame_layout_entries(device);
    entries.push(wgpu::BindGroupLayoutEntry {
        binding: HISTOGRAM_BINDING,
        visibility: wgpu::ShaderStages::FRAGMENT,
        ty: wgpu::BindingType::Buffer {
            ty: wgpu::BufferBindingType::Storage { read_only: false },
            has_dynamic_offset: false,
            min_binding_size: wgpu::BufferSize::new(HISTOGRAM_BYTES),
        },
        count: None,
    });
    device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
        label: Some("frame with local-light histogram"),
        entries: &entries,
    })
}

pub(crate) fn source(source: &str) -> String {
    // The specular_disabled twin of scene_local_radiance repeats the stock walker
    // text these anchors match, so the anchors that occur in it carry count 2 and
    // the instrumented variant instruments both walkers.
    const NAME: &str = "local-light histogram variant";
    let source = source
        .anchored(NAME, 2,
            "light: SceneLocalLight, receiver_mask: u32)",
            "light: SceneLocalLight, receiver_mask: u32, survivors: ptr<function, u32>)")
        .anchored(NAME, 2,
            "let ratio = distance / light.position_range.w;",
            "*survivors += 1u;\n    let ratio = distance / light.position_range.w;")
        .anchored(NAME, 1,
            "if words == 0u || mask == 0u || frame.grading.y != 0.0 { return vec3<f32>(0.0); }",
            "if words == 0u || mask == 0u || frame.grading.y != 0.0 {\n        record_local_light_counts(0u, 0u);\n        return vec3<f32>(0.0);\n    }")
        .anchored(NAME, 2,
            "var radiance = vec3<f32>(0.0);\n    for (var word",
            "var candidates = 0u;\n    var survivors = 0u;\n    var radiance = vec3<f32>(0.0);\n    for (var word")
        .anchored(NAME, 2,
            "let bit = firstTrailingBit(bits);",
            "candidates += 1u;\n            let bit = firstTrailingBit(bits);")
        .anchored(NAME, 2,
            "scene_local_lights.lights[word * 32u + bit], mask);",
            "scene_local_lights.lights[word * 32u + bit], mask, &survivors);")
        .anchored(NAME, 2,
            "bits &= bits - 1u;\n        }\n    }\n    return radiance;",
            "bits &= bits - 1u;\n        }\n    }\n    record_local_light_counts(candidates, survivors);\n    return radiance;");
    format!(
        "{source}\n{}",
        include_str!("../shader/local_light_histogram.wgsl")
    )
}
