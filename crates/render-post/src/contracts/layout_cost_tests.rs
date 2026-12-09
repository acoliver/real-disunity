//! Steady-frame cost of binding metadata checks: limits are settled once when a
//! `CheckedBindings` is built, so a steady frame performs no layout-limit work.
use super::binding_cost_tests::checked_group;
use super::registry_tests::texture;
use super::texture_validation_test_support::measure_layout_limits;
use super::*;

fn uniform_buffer(device: &wgpu::Device) -> wgpu::Buffer {
    device.create_buffer(&wgpu::BufferDescriptor {
        label: None,
        size: 512,
        usage: wgpu::BufferUsages::UNIFORM,
        mapped_at_creation: false,
    })
}

#[test]
fn cost_steady_validation_does_not_recount_binding_metadata() {
    let (device, _) = wgpu::Device::noop(&wgpu::DeviceDescriptor::default());
    let mut registry = ResourceRegistry::default();
    let group = checked_group(&device, &mut registry);
    let pass = RasterPass {
        id: RasterId::new(crate::StageId::new("steady", 0), 0),
        colors: Vec::new(),
        depth: None,
        uses: group
            .0
            .entries
            .iter()
            .map(|entry| ResourceUse::read(entry.view.clone(), UseKind::Sampled))
            .collect(),
        bindings: vec![group.clone()],
    };
    group.validate(&registry, &pass).unwrap();
    let ((), evaluations) = measure_layout_limits(|| group.validate(&registry, &pass).unwrap());
    assert_eq!(
        evaluations, 0,
        "steady validation re-evaluated layout limits"
    );
}

#[test]
fn cost_building_binding_metadata_evaluates_layout_limits_once() {
    let (device, _) = wgpu::Device::noop(&wgpu::DeviceDescriptor::default());
    let mut registry = ResourceRegistry::default();
    let ((), evaluations) = measure_layout_limits(|| {
        checked_group(&device, &mut registry);
    });
    assert_eq!(
        evaluations, 1,
        "building a group evaluated layout limits more than once"
    );
}

#[test]
fn cost_binding_metadata_over_limits_is_rejected_when_built() {
    let (device, _) = wgpu::Device::noop(&wgpu::DeviceDescriptor::default());
    let mut registry = ResourceRegistry::default();
    let key = registry
        .import(
            &texture(&device),
            ResourceLifetime::PersistentMutable,
            Semantic::Unspecified,
            Some(1),
            &[],
        )
        .unwrap();
    let view = registry
        .view(key, TextureRange::single(0, 0, wgpu::TextureAspect::All), 1)
        .unwrap();
    let kind = TextureBindingKind::Sampled(wgpu::TextureSampleType::Float { filterable: false });
    let textures: Vec<TextureBinding> = (0..=device.limits().max_sampled_textures_per_shader_stage)
        .map(|binding| TextureBinding {
            binding,
            visibility: wgpu::ShaderStages::COMPUTE,
            view: view.clone(),
            samples: 1,
            semantic: Semantic::Unspecified,
            kind,
        })
        .collect();
    assert!(CheckedBindings::build(&device, &registry, &textures).is_err());
}

#[test]
fn cost_binding_metadata_over_dynamic_limits_is_rejected_when_built() {
    let (device, _) = wgpu::Device::noop(&wgpu::DeviceDescriptor::default());
    let mut registry = ResourceRegistry::default();
    let key = registry
        .import_buffer(
            &uniform_buffer(&device),
            ResourceLifetime::PersistentMutable,
            Some(1),
        )
        .unwrap();
    let count = device
        .limits()
        .max_dynamic_uniform_buffers_per_pipeline_layout
        + 1;
    let mut bindings = Vec::new();
    for binding in 0..count {
        bindings.push(BufferBinding {
            binding,
            visibility: wgpu::ShaderStages::COMPUTE,
            view: registry.buffer_view(key, 0..16, 1).unwrap(),
            kind: BufferBindingKind::Uniform,
            dynamic_offset: Some(16),
        });
    }
    assert!(CheckedBindings::build_with_buffers(&device, &registry, &[], &bindings).is_err());
}
