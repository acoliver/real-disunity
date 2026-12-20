//! Texture views survive from one registry to the next that is built from its import keys.

use super::{
    AllocationKey, ResourceImportKeys, ResourceLifetime, ResourceRegistry, Semantic, TextureRange,
};

const SRGB: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8UnormSrgb;

fn texture(device: &wgpu::Device, format: wgpu::TextureFormat) -> wgpu::Texture {
    device.create_texture(&wgpu::TextureDescriptor {
        label: None,
        size: wgpu::Extent3d {
            width: 4,
            height: 4,
            depth_or_array_layers: 2,
        },
        mip_level_count: 2,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format,
        usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::RENDER_ATTACHMENT,
        view_formats: if format == wgpu::TextureFormat::Rgba8Unorm {
            &[SRGB]
        } else {
            &[]
        },
    })
}

fn import(registry: &mut ResourceRegistry, texture: &wgpu::Texture) -> AllocationKey {
    registry
        .import(
            texture,
            ResourceLifetime::PersistentMutable,
            Semantic::Unspecified,
            Some(1),
            if texture.format() == wgpu::TextureFormat::Rgba8Unorm {
                &[SRGB]
            } else {
                &[]
            },
        )
        .unwrap()
}

fn range(mip: u32, layer: u32, aspect: wgpu::TextureAspect) -> TextureRange {
    TextureRange::single(mip, layer, aspect)
}

/// One frame: a registry built from `keys` imports `textures` and asks for the view of each.
fn frame(
    keys: ResourceImportKeys,
    textures: &[&wgpu::Texture],
) -> (ResourceRegistry, Vec<AllocationKey>, ResourceImportKeys) {
    let mut registry = ResourceRegistry::reusing_import_keys(keys);
    let allocations: Vec<_> = textures.iter().map(|t| import(&mut registry, t)).collect();
    for key in &allocations {
        registry
            .view(*key, range(0, 0, wgpu::TextureAspect::All), 1)
            .unwrap();
    }
    let next = registry.finish_imports();
    (registry, allocations, next)
}

#[test]
fn a_registry_built_from_the_previous_keys_gets_the_same_view() {
    let (device, _) = wgpu::Device::noop(&wgpu::DeviceDescriptor::default());
    let texture = texture(&device, wgpu::TextureFormat::Rgba8Unorm);
    let mut first = ResourceRegistry::default();
    let key = import(&mut first, &texture);
    let all = range(0, 0, wgpu::TextureAspect::All);
    let view = first.view(key, all.clone(), 1).unwrap();
    assert_eq!(first.view(key, all.clone(), 2).unwrap().view, view.view);
    let keys = first.finish_imports();

    let mut second = ResourceRegistry::reusing_import_keys(keys);
    let key = import(&mut second, &texture);
    let again = second.view(key, all, 1).unwrap();
    assert_eq!(again.view, view.view, "same texture and selection");
    assert_eq!(
        (again.dimension, again.format),
        (view.dimension, view.format)
    );
}

#[test]
fn a_different_range_dimension_or_format_never_reuses_a_view() {
    let (device, _) = wgpu::Device::noop(&wgpu::DeviceDescriptor::default());
    let texture = texture(&device, wgpu::TextureFormat::Rgba8Unorm);
    let mut first = ResourceRegistry::default();
    let key = import(&mut first, &texture);
    let all = range(0, 0, wgpu::TextureAspect::All);
    let base = first.view(key, all.clone(), 1).unwrap().view;
    let keys = first.finish_imports();

    let mut second = ResourceRegistry::reusing_import_keys(keys);
    let key = import(&mut second, &texture);
    let other_mip = second
        .view(key, range(1, 0, wgpu::TextureAspect::All), 1)
        .unwrap();
    let other_layer = second
        .view(key, range(0, 1, wgpu::TextureAspect::All), 1)
        .unwrap();
    let array = second
        .view_dimension(key, all.clone(), 1, wgpu::TextureViewDimension::D2Array)
        .unwrap();
    let srgb = second
        .view_format(key, all.clone(), 1, wgpu::TextureViewDimension::D2, SRGB)
        .unwrap();
    let views = [&other_mip.view, &other_layer.view, &array.view, &srgb.view];
    for (i, view) in views.iter().enumerate() {
        assert_ne!(**view, base, "selection {i} reused the base view");
        for other in &views[i + 1..] {
            assert_ne!(*view, *other, "distinct selections shared a view");
        }
    }
    assert_eq!(srgb.view.texture(), &texture);
    assert_eq!(srgb.format, SRGB);
}

#[test]
fn a_different_aspect_never_reuses_a_view() {
    let (device, _) = wgpu::Device::noop(&wgpu::DeviceDescriptor::default());
    let texture = texture(&device, wgpu::TextureFormat::Depth24PlusStencil8);
    let mut first = ResourceRegistry::default();
    let key = import(&mut first, &texture);
    let depth = first
        .view(key, range(0, 0, wgpu::TextureAspect::DepthOnly), 1)
        .unwrap()
        .view;
    let keys = first.finish_imports();

    let mut second = ResourceRegistry::reusing_import_keys(keys);
    let key = import(&mut second, &texture);
    let again = second
        .view(key, range(0, 0, wgpu::TextureAspect::DepthOnly), 1)
        .unwrap()
        .view;
    let stencil = second
        .view(key, range(0, 0, wgpu::TextureAspect::StencilOnly), 1)
        .unwrap()
        .view;
    assert_eq!(again, depth);
    assert_ne!(stencil, depth);
}

#[test]
fn a_replaced_or_recreated_texture_gets_a_new_view() {
    let (device, _) = wgpu::Device::noop(&wgpu::DeviceDescriptor::default());
    let old = texture(&device, wgpu::TextureFormat::Rgba8Unorm);
    let all = range(0, 0, wgpu::TextureAspect::All);
    let mut first = ResourceRegistry::default();
    let key = import(&mut first, &old);
    let old_view = first.view(key, all.clone(), 1).unwrap().view;
    let keys = first.finish_imports();

    let mut second = ResourceRegistry::reusing_import_keys(keys.clone());
    let key = import(&mut second, &old);
    let new = texture(&device, wgpu::TextureFormat::Rgba8Unorm);
    let replaced = second.replace(key, &new).unwrap();
    let view = second.view(replaced, all.clone(), 1).unwrap().view;
    assert_ne!(view, old_view);
    assert_eq!(view.texture(), &new);

    let mut third = ResourceRegistry::reusing_import_keys(keys);
    let recreated = texture(&device, wgpu::TextureFormat::Rgba8Unorm);
    let key = import(&mut third, &recreated);
    let view = third.view(key, all, 1).unwrap().view;
    assert_ne!(view, old_view);
    assert_eq!(view.texture(), &recreated);
}

#[test]
fn views_of_textures_no_longer_imported_are_released() {
    let (device, _) = wgpu::Device::noop(&wgpu::DeviceDescriptor::default());
    let kept = texture(&device, wgpu::TextureFormat::Rgba8Unorm);
    let gone = texture(&device, wgpu::TextureFormat::Rgba8Unorm);
    let (registry, _, keys) = frame(ResourceImportKeys::default(), &[&kept, &gone]);
    assert_eq!(registry.cached_view_count(), 2);

    let (registry, _, keys) = frame(keys, &[&kept]);
    assert_eq!(
        registry.cached_view_count(),
        1,
        "the dropped texture's view is released"
    );
    let (registry, _, _) = frame(keys, &[&kept]);
    assert_eq!(
        registry.cached_view_count(),
        1,
        "a steady frame does not grow the cache"
    );
}
