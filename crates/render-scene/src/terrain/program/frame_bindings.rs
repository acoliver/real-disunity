use wgpu::ShaderStages;
use worldrunner_render_program::binding::{
    BindingAddress, ResourceBinding, ResourceKind, ResourceLayout,
};

use super::{declare, filtering, float, read_only, semantic};

/// What the shader reads from the frame group, set 0.
pub(crate) fn frame_bindings(limits: &wgpu::Limits, source: &str) -> ResourceLayout {
    let mut bindings = base_bindings();
    append_local_lights(&mut bindings);
    append_decal_bindings(&mut bindings, limits);
    append_histogram_binding(&mut bindings, source);
    ResourceLayout::new(bindings)
}

fn base_bindings() -> Vec<ResourceBinding> {
    use wgpu::TextureViewDimension::D2Array;
    let (fragment, both) = (ShaderStages::FRAGMENT, ShaderStages::VERTEX_FRAGMENT);
    vec![
        declare(
            BindingAddress { set: 0, binding: 0 },
            semantic::FRAME,
            both,
            ResourceKind::Uniform {
                min_size: crate::frame::FRAME_UNIFORM_BYTES as u64,
            },
        ),
        declare(
            BindingAddress { set: 0, binding: 1 },
            semantic::DECALS,
            fragment,
            ResourceKind::Uniform {
                min_size: crate::draw::decals::BYTES as u64,
            },
        ),
        declare(
            BindingAddress { set: 0, binding: 2 },
            semantic::DECAL_ALBEDO,
            fragment,
            float(D2Array),
        ),
        declare(
            BindingAddress { set: 0, binding: 3 },
            semantic::DECAL_SAMPLER,
            fragment,
            filtering(),
        ),
        declare(
            BindingAddress { set: 0, binding: 4 },
            semantic::DECAL_NORMAL,
            fragment,
            float(D2Array),
        ),
        declare(
            BindingAddress { set: 0, binding: 5 },
            semantic::DECAL_SURFACE,
            fragment,
            float(D2Array),
        ),
    ]
}

fn append_local_lights(bindings: &mut Vec<ResourceBinding>) {
    bindings.push(declare(
        BindingAddress {
            set: 0,
            binding: crate::draw::local_lights::BINDING,
        },
        "scene.local_lights",
        ShaderStages::FRAGMENT,
        read_only(crate::draw::local_lights::BYTES),
    ));
}

fn append_decal_bindings(bindings: &mut Vec<ResourceBinding>, limits: &wgpu::Limits) {
    use wgpu::TextureViewDimension::D2Array;
    bindings.extend(
        crate::draw::decals::extra_bindings(limits).map(|(binding, semantic)| {
            declare(
                BindingAddress { set: 0, binding },
                semantic,
                ShaderStages::FRAGMENT,
                float(D2Array),
            )
        }),
    );
}

fn append_histogram_binding(bindings: &mut Vec<ResourceBinding>, source: &str) {
    use crate::draw::local_light_diagnostics::{
        HISTOGRAM_BINDING, HISTOGRAM_BYTES, HISTOGRAM_SHADER_MARKER,
    };
    if source.contains(HISTOGRAM_SHADER_MARKER) {
        bindings.push(declare(
            BindingAddress {
                set: 0,
                binding: HISTOGRAM_BINDING,
            },
            "scene.local_light_histogram",
            ShaderStages::FRAGMENT,
            ResourceKind::Storage {
                access: worldrunner_render_program::binding::StorageAccess::ReadWrite,
                min_size: HISTOGRAM_BYTES,
            },
        ));
    }
}
