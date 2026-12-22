//! Generation-local external groups: cache hits and misses on exact imports, store and
//! generation isolation, and failure isolation.
use super::{GameExternalSet, GameResources};
use crate::device::GpuContext;
use worldrunner_render_program::binding::ResourceKind::Uniform;
use worldrunner_render_program::binding::{
    BindingAddress, BindingSource, EngineSemantic, ResourceBinding, ResourceKind, ResourceLayout,
};
use worldrunner_render_program::error::ProgramError;
use worldrunner_render_program::runtime::{ExternalSet, Import};

fn resources() -> (GpuContext, GameResources) {
    let context = GpuContext::shared_for_test_with_features(wgpu::Features::empty()).unwrap();
    let resources = GameResources::new(
        context.device(),
        context.submission(),
        super::super::resources::SharedTextures::default(),
    );
    (context, resources)
}

fn layout() -> ResourceLayout {
    ResourceLayout::new(vec![
        ResourceBinding {
            at: BindingAddress { set: 1, binding: 0 },
            source: BindingSource::Engine(EngineSemantic::named("params")),
            visibility: wgpu::ShaderStages::FRAGMENT,
            kind: Uniform { min_size: 16 },
        },
        ResourceBinding {
            at: BindingAddress { set: 1, binding: 1 },
            source: BindingSource::Engine(EngineSemantic::named("sample")),
            visibility: wgpu::ShaderStages::FRAGMENT,
            kind: ResourceKind::Texture {
                dimension: wgpu::TextureViewDimension::D2,
                sample: wgpu::TextureSampleType::Float { filterable: true },
                multisampled: false,
            },
        },
        ResourceBinding {
            at: BindingAddress { set: 1, binding: 2 },
            source: BindingSource::Engine(EngineSemantic::named("sampled")),
            visibility: wgpu::ShaderStages::FRAGMENT,
            kind: ResourceKind::Sampler(wgpu::SamplerBindingType::Filtering),
        },
    ])
}

fn external_set(resources: &GameResources) -> ExternalSet {
    let runtime = resources.runtime();
    runtime
        .external_set(layout())
        .expect("a set layout for the synthetic external set")
}

fn uniform_buffer(device: &wgpu::Device, fill: u8) -> wgpu::Buffer {
    let buffer = device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("external params"),
        size: 16,
        usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: true,
    });
    if let Ok(mut range) = buffer.get_mapped_range_mut(..) {
        range.slice(..).copy_from_slice(&[fill; 16]);
    }
    buffer.unmap();
    buffer
}

fn texture(device: &wgpu::Device) -> wgpu::Texture {
    texture_with_mips(device, 1)
}

fn texture_with_mips(device: &wgpu::Device, mip_level_count: u32) -> wgpu::Texture {
    device.create_texture(&wgpu::TextureDescriptor {
        label: Some("external sample"),
        size: wgpu::Extent3d {
            width: 4,
            height: 4,
            depth_or_array_layers: 1,
        },
        mip_level_count,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::Rgba8Unorm,
        usage: wgpu::TextureUsages::TEXTURE_BINDING,
        view_formats: &[],
    })
}

fn sampler(device: &wgpu::Device, filtering: bool) -> wgpu::Sampler {
    device.create_sampler(&wgpu::SamplerDescriptor {
        mag_filter: if filtering {
            wgpu::FilterMode::Linear
        } else {
            wgpu::FilterMode::Nearest
        },
        min_filter: if filtering {
            wgpu::FilterMode::Linear
        } else {
            wgpu::FilterMode::Nearest
        },
        ..Default::default()
    })
}

fn base_imports(device: &wgpu::Device, params: wgpu::Buffer) -> Vec<Import> {
    let sample = texture(device);
    vec![
        Import::buffer(EngineSemantic::named("params"), params),
        Import::texture(
            EngineSemantic::named("sample"),
            sample.clone(),
            sample.create_view(&wgpu::TextureViewDescriptor::default()),
        ),
        Import::sampler(EngineSemantic::named("sampled"), sampler(device, true)),
    ]
}

#[test]
fn groups_track_exact_imports() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let (context, resources) = resources();
    let device = context.device();
    let set = external_set(&resources);
    let base = base_imports(device, uniform_buffer(device, 0));
    let mut external = GameExternalSet::new(set, base.clone());
    let built = |resources: &GameResources| resources.runtime().stats().bind_groups_built;
    let before = built(&resources);
    let params = uniform_buffer(device, 0);
    let sample = texture(device);
    let sample_view = sample.create_view(&wgpu::TextureViewDescriptor::default());
    let current = |sample_view: &wgpu::TextureView, sampler: &wgpu::Sampler| -> Vec<Import> {
        vec![
            Import::buffer(EngineSemantic::named("params"), params.clone()),
            Import::texture(
                EngineSemantic::named("sample"),
                sample.clone(),
                sample_view.clone(),
            ),
            Import::sampler(EngineSemantic::named("sampled"), sampler.clone()),
        ]
    };
    let linear = sampler(device, true);
    let first = external
        .resolve(&resources, &current(&sample_view, &linear))
        .unwrap();
    let second = external
        .resolve(&resources, &current(&sample_view, &linear))
        .unwrap();
    assert_eq!(
        first.set(),
        second.set(),
        "an exact repeat returns the same set"
    );
    assert_eq!(built(&resources), before + 1, "an exact repeat hits");
    assert_eq!(external.cache_key_allocations, 1);
    let nearest = sampler(device, false);
    external
        .resolve(&resources, &current(&sample_view, &nearest))
        .unwrap();
    assert_eq!(built(&resources), before + 2, "a sampler change misses");
    let other_view = sample.create_view(&wgpu::TextureViewDescriptor {
        base_mip_level: 0,
        ..Default::default()
    });
    external
        .resolve(&resources, &current(&other_view, &linear))
        .unwrap();
    assert_eq!(built(&resources), before + 3, "a different view misses");
    let other_params = uniform_buffer(device, 7);
    let mut different_buffer = current(&sample_view, &linear);
    different_buffer[0] = Import::buffer(EngineSemantic::named("params"), other_params);
    external.resolve(&resources, &different_buffer).unwrap();
    assert_eq!(built(&resources), before + 4, "a different buffer misses");
}

#[test]
fn replacement_texture_is_a_distinct_import() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let (context, resources) = resources();
    let device = context.device();
    let mut external = GameExternalSet::new(
        external_set(&resources),
        base_imports(device, uniform_buffer(device, 0)),
    );
    let params = uniform_buffer(device, 0);
    let sampled = sampler(device, true);
    let imports = |texture: &wgpu::Texture| {
        vec![
            Import::buffer(EngineSemantic::named("params"), params.clone()),
            Import::texture(
                EngineSemantic::named("sample"),
                texture.clone(),
                texture.create_view(&wgpu::TextureViewDescriptor::default()),
            ),
            Import::sampler(EngineSemantic::named("sampled"), sampled.clone()),
        ]
    };
    let first_texture = texture(device);
    let second_texture = texture(device);
    let before = resources.runtime().stats().bind_groups_built;
    external
        .resolve(&resources, &imports(&first_texture))
        .unwrap();
    external
        .resolve(&resources, &imports(&second_texture))
        .unwrap();
    assert_eq!(resources.runtime().stats().bind_groups_built, before + 2);
}

#[test]
fn buffer_slices_and_texture_ranges_are_distinct_imports() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let (context, resources) = resources();
    let device = context.device();
    let mut external = GameExternalSet::new(
        external_set(&resources),
        base_imports(device, uniform_buffer(device, 0)),
    );
    let params = device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("external parameter records"),
        size: 512,
        usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    });
    let sample = texture_with_mips(device, 2);
    let sampler = sampler(device, true);
    let before = resources.runtime().stats().bind_groups_built;
    let imports = |offset, base_mip| {
        vec![
            Import::buffer_range(EngineSemantic::named("params"), params.clone(), offset, 16),
            Import::texture_range(
                EngineSemantic::named("sample"),
                sample.clone(),
                sample.create_view(&wgpu::TextureViewDescriptor {
                    base_mip_level: base_mip,
                    mip_level_count: Some(1),
                    ..Default::default()
                }),
                wgpu::TextureViewDimension::D2,
                worldrunner_render_post::contracts::TextureRange::single(
                    base_mip,
                    0,
                    wgpu::TextureAspect::All,
                ),
            ),
            Import::sampler(EngineSemantic::named("sampled"), sampler.clone()),
        ]
    };
    external.resolve(&resources, &imports(0, 0)).unwrap();
    external.resolve(&resources, &imports(256, 0)).unwrap();
    external.resolve(&resources, &imports(256, 1)).unwrap();
    assert_eq!(resources.runtime().stats().bind_groups_built, before + 3);
}

#[test]
fn replacement_and_failure_isolate_groups() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let (context, resources) = resources();
    let device = context.device();
    let set = external_set(&resources);
    let params = uniform_buffer(device, 0);
    let sample = texture(device);
    let view = sample.create_view(&wgpu::TextureViewDescriptor::default());
    let current = vec![
        Import::buffer(EngineSemantic::named("params"), params.clone()),
        Import::texture(
            EngineSemantic::named("sample"),
            sample.clone(),
            view.clone(),
        ),
        Import::sampler(EngineSemantic::named("sampled"), sampler(device, true)),
    ];
    let base = base_imports(device, uniform_buffer(device, 0));
    let mut external = GameExternalSet::new(set, base);
    external.resolve(&resources, &current).unwrap();
    let second = GameResources::new(
        device,
        context.submission(),
        super::super::resources::SharedTextures::default(),
    );
    external.resolve(&second, &current).unwrap();
    let built = second.runtime().stats().bind_groups_built;
    assert_eq!(built, 1, "a second store builds its own group");
    let short = uniform_buffer(device, 0);
    let short_range = Import::buffer_range(EngineSemantic::named("params"), short, 0, 8);
    let wrong = vec![
        short_range,
        Import::texture(
            EngineSemantic::named("sample"),
            sample.clone(),
            view.clone(),
        ),
        Import::sampler(EngineSemantic::named("sampled"), sampler(device, true)),
    ];
    let error = external.resolve(&second, &wrong).unwrap_err();
    assert!(
        matches!(error, ProgramError::BufferTooSmall { .. }),
        "{error:?}"
    );
    let group = external.resolve(&second, &current).unwrap();
    assert_eq!(group.set(), 1, "a corrected retry publishes again");
    // A set whose base holds no sampler: a frame that omits it has no import for the
    // binding, so preparation refuses with MissingImport.
    let partial_base = base_imports(device, uniform_buffer(device, 0))[..2].to_vec();
    let mut partial = GameExternalSet::new(external_set(&second), partial_base);
    let missing = current[..2].to_vec();
    assert!(matches!(
        partial.resolve(&second, &missing),
        Err(ProgramError::MissingImport { .. })
    ));
}

#[test]
fn shadow_drop_restores_neutral_base() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let (context, resources) = resources();
    let device = context.device();
    let set = external_set(&resources);
    let base = base_imports(device, uniform_buffer(device, 0));
    let mut external = GameExternalSet::new(set, base);
    let built = |resources: &GameResources| resources.runtime().stats().bind_groups_built;
    let before = built(&resources);
    let params = uniform_buffer(device, 0);
    let sample = texture(device);
    let current = vec![
        Import::buffer(EngineSemantic::named("params"), params.clone()),
        Import::texture(
            EngineSemantic::named("sample"),
            sample.clone(),
            sample.create_view(&wgpu::TextureViewDescriptor::default()),
        ),
        Import::sampler(EngineSemantic::named("sampled"), sampler(device, true)),
    ];
    external.resolve(&resources, &current).unwrap();
    external.resolve(&resources, &[]).unwrap();
    assert_eq!(
        built(&resources),
        before + 2,
        "dropping the overlay rebuilds from the base"
    );
    external.resolve(&resources, &current).unwrap();
    assert_eq!(
        built(&resources),
        before + 2,
        "returning to the current set hits"
    );
}

#[test]
fn three_recent_import_sets_reuse_and_uniform_writes_hit() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let (context, resources) = resources();
    let device = context.device();
    let mut external = GameExternalSet::new(
        external_set(&resources),
        base_imports(device, uniform_buffer(device, 0)),
    );
    let params = uniform_buffer(device, 0);
    let sample = texture(device);
    let view_a = sample.create_view(&wgpu::TextureViewDescriptor::default());
    let view_b = sample.create_view(&wgpu::TextureViewDescriptor {
        base_mip_level: 0,
        ..Default::default()
    });
    let sample_c = texture(device);
    let view_c = sample_c.create_view(&wgpu::TextureViewDescriptor::default());
    let linear = sampler(device, true);
    let imports = |texture: &wgpu::Texture, view: &wgpu::TextureView| {
        vec![
            Import::buffer(EngineSemantic::named("params"), params.clone()),
            Import::texture(
                EngineSemantic::named("sample"),
                texture.clone(),
                view.clone(),
            ),
            Import::sampler(EngineSemantic::named("sampled"), linear.clone()),
        ]
    };
    let before = resources.runtime().stats().bind_groups_built;
    external
        .resolve(&resources, &imports(&sample, &view_a))
        .unwrap();
    context.submission().write_buffer(&params, 0, &[7; 16]);
    external
        .resolve(&resources, &imports(&sample, &view_a))
        .unwrap();
    assert_eq!(resources.runtime().stats().bind_groups_built, before + 1);
    external
        .resolve(&resources, &imports(&sample, &view_b))
        .unwrap();
    external
        .resolve(&resources, &imports(&sample_c, &view_c))
        .unwrap();
    external
        .resolve(&resources, &imports(&sample, &view_a))
        .unwrap();
    assert_eq!(resources.runtime().stats().bind_groups_built, before + 3);
}

#[test]
fn fourth_distinct_import_set_evicts_the_oldest() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let (context, resources) = resources();
    let device = context.device();
    let mut external = GameExternalSet::new(
        external_set(&resources),
        base_imports(device, uniform_buffer(device, 0)),
    );
    let params = uniform_buffer(device, 0);
    let linear = sampler(device, true);
    let sample_a = texture(device);
    let sample_b = texture(device);
    let sample_c = texture(device);
    let sample_d = texture(device);
    let view =
        |texture: &wgpu::Texture| texture.create_view(&wgpu::TextureViewDescriptor::default());
    let view_a = view(&sample_a);
    let view_b = view(&sample_b);
    let view_c = view(&sample_c);
    let view_d = view(&sample_d);
    let imports = |texture: &wgpu::Texture, view: &wgpu::TextureView| {
        vec![
            Import::buffer(EngineSemantic::named("params"), params.clone()),
            Import::texture(
                EngineSemantic::named("sample"),
                texture.clone(),
                view.clone(),
            ),
            Import::sampler(EngineSemantic::named("sampled"), linear.clone()),
        ]
    };
    let before = resources.runtime().stats().bind_groups_built;
    external
        .resolve(&resources, &imports(&sample_a, &view_a))
        .unwrap();
    external
        .resolve(&resources, &imports(&sample_b, &view_b))
        .unwrap();
    external
        .resolve(&resources, &imports(&sample_c, &view_c))
        .unwrap();
    external
        .resolve(&resources, &imports(&sample_d, &view_d))
        .unwrap();
    assert_eq!(resources.runtime().stats().bind_groups_built, before + 4);
    external
        .resolve(&resources, &imports(&sample_a, &view_a))
        .unwrap();
    assert_eq!(
        resources.runtime().stats().bind_groups_built,
        before + 5,
        "returning to the first set after four distinct sets rebuilds"
    );
    external
        .resolve(&resources, &imports(&sample_c, &view_c))
        .unwrap();
    assert_eq!(
        resources.runtime().stats().bind_groups_built,
        before + 5,
        "returning to a set among the last three hits"
    );
    external
        .resolve(&resources, &imports(&sample_d, &view_d))
        .unwrap();
    assert_eq!(
        resources.runtime().stats().bind_groups_built,
        before + 5,
        "returning to another of the last three hits"
    );
    external
        .resolve(&resources, &imports(&sample_b, &view_b))
        .unwrap();
    assert_eq!(
        resources.runtime().stats().bind_groups_built,
        before + 6,
        "the set evicted by the first set's rebuild misses again"
    );
}
