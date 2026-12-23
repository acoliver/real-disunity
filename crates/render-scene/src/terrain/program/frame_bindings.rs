use wgpu::ShaderStages;
use worldrunner_render_program::binding::{BindingAddress, ResourceKind, ResourceLayout};

use super::{declare, filtering, float, read_only, semantic};

/// What the shader reads from the frame group, set 0.
pub(crate) fn frame_bindings(limits: &wgpu::Limits, source: &str) -> ResourceLayout {
    use crate::draw::local_light_diagnostics::{
        HISTOGRAM_BINDING, HISTOGRAM_BYTES, HISTOGRAM_SHADER_MARKER,
    };
    use wgpu::TextureViewDimension::D2Array;
    let (fragment, both) = (ShaderStages::FRAGMENT, ShaderStages::VERTEX_FRAGMENT);
    let mut bindings = vec![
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
    ];
    bindings.push(declare(
        BindingAddress {
            set: 0,
            binding: crate::draw::local_lights::BINDING,
        },
        "scene.local_lights",
        fragment,
        read_only(crate::draw::local_lights::BYTES),
    ));
    bindings.extend(
        crate::draw::decals::extra_bindings(limits).map(|(binding, semantic)| {
            declare(
                BindingAddress { set: 0, binding },
                semantic,
                fragment,
                float(D2Array),
            )
        }),
    );
    if source.contains(HISTOGRAM_SHADER_MARKER) {
        bindings.push(declare(
            BindingAddress {
                set: 0,
                binding: HISTOGRAM_BINDING,
            },
            "scene.local_light_histogram",
            fragment,
            ResourceKind::Storage {
                access: worldrunner_render_program::binding::StorageAccess::ReadWrite,
                min_size: HISTOGRAM_BYTES,
            },
        ));
    }
    ResourceLayout::new(bindings)
}
