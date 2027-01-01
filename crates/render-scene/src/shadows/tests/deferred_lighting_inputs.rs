//! Deferred lighting consumes the same frame-scoped inputs as forward receivers.
use super::deferred_gbuffer::route;
use super::deferred_plain::render_plain;
use super::*;
use std::sync::Arc;
use worldrunner_render_program::binding::{
    BindingAddress, BindingSource, EngineSemantic, ResourceBinding, ResourceKind, ResourceLayout,
};
use worldrunner_render_program::module::StageSource;

fn ao_route() -> crate::draw::DeferredRoute {
    let source = "
@group(1) @binding(0) var ao: texture_2d<f32>;
@fragment fn fs_light(@builtin(position) at: vec4<f32>) -> @location(0) vec4<f32> {
    let value = textureLoad(ao, vec2<i32>(0), 0).r;
    return vec4<f32>(value, value, value, 1.0);
}";
    route().with_lighting(
        StageSource::Wgsl(Arc::from(source)),
        "fs_light",
        ResourceLayout::new(vec![binding(
            0,
            "scene.ssao",
            ResourceKind::Texture {
                dimension: wgpu::TextureViewDimension::D2,
                sample: wgpu::TextureSampleType::Float { filterable: false },
                multisampled: false,
            },
        )]),
    )
}

fn environment_route() -> crate::draw::DeferredRoute {
    let source = "
@group(1) @binding(0) var environment: texture_cube<f32>;
@group(1) @binding(1) var environment_sampler: sampler;
@fragment fn fs_light() -> @location(0) vec4<f32> {
    return vec4<f32>(textureSampleLevel(environment, environment_sampler, vec3<f32>(0.0, 1.0, 0.0), 0.0).rgb, 1.0);
}";
    route().with_lighting(
        StageSource::Wgsl(Arc::from(source)),
        "fs_light",
        ResourceLayout::new(vec![
            binding(
                0,
                "scene.specular_cube",
                ResourceKind::Texture {
                    dimension: wgpu::TextureViewDimension::Cube,
                    sample: wgpu::TextureSampleType::Float { filterable: true },
                    multisampled: false,
                },
            ),
            binding(
                1,
                "scene.specular_sampler",
                ResourceKind::Sampler(wgpu::SamplerBindingType::Filtering),
            ),
        ]),
    )
}

#[test]
fn absent_ambient_occlusion_is_imported_as_white() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = context();
    let (image, albedo) = render_plain(&context, Some(ao_route()));
    let covered = albedo.unwrap();
    assert!(covered.contains(&super::deferred_gbuffer::ALBEDO));
    assert!(
        covered
            .iter()
            .zip(image)
            .filter(|(g, _)| **g == super::deferred_gbuffer::ALBEDO)
            .all(|(_, pixel)| pixel[0] >= 125),
        "AO neutral is white on covered texels after HDR tone mapping"
    );
}

#[test]
fn absent_environment_is_imported_as_black() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = context();
    let (image, albedo) = render_plain(&context, Some(environment_route()));
    let covered = albedo.unwrap();
    assert!(covered.contains(&super::deferred_gbuffer::ALBEDO));
    assert!(
        covered
            .iter()
            .zip(image)
            .filter(|(g, _)| **g == super::deferred_gbuffer::ALBEDO)
            .all(|(_, pixel)| pixel[0] <= 2),
        "environment neutral is black on covered texels"
    );
}

pub(super) fn binding(index: u32, semantic: &'static str, kind: ResourceKind) -> ResourceBinding {
    ResourceBinding {
        at: BindingAddress {
            set: 1,
            binding: index,
        },
        source: BindingSource::Engine(EngineSemantic::named(semantic)),
        visibility: wgpu::ShaderStages::FRAGMENT,
        kind,
    }
}

pub(super) fn depth_probe_route() -> crate::draw::DeferredRoute {
    let source = "\n@group(1) @binding(0) var depth: texture_depth_2d;\n@fragment fn fs_light(@builtin(position) at: vec4<f32>) -> @location(0) vec4<f32> {\n let value = textureLoad(depth, vec2<i32>(at.xy), 0);\n if value < 1.0 { return vec4(1.0, 0.0, 0.0, 1.0); }\n return vec4(0.0, 1.0, 0.0, 1.0);\n}";
    super::deferred_gbuffer::route().with_lighting(
        worldrunner_render_program::module::StageSource::Wgsl(std::sync::Arc::from(source)),
        "fs_light",
        worldrunner_render_program::binding::ResourceLayout::new(vec![binding(
            0,
            "deferred.depth",
            ResourceKind::Texture {
                dimension: wgpu::TextureViewDimension::D2,
                sample: wgpu::TextureSampleType::Depth,
                multisampled: false,
            },
        )]),
    )
}
