use super::*;

#[test]
fn a_texture_in_another_format_than_the_shaders_is_refused_by_name() {
    let gpu = Gpu::new();
    let mut runtime = gpu.runtime();
    let writer = writer(&runtime);
    let texture = texture_for(
        &mut runtime,
        [4, 4, 1],
        TextureDimension::D2,
        TextureFormat::Rgba16Float,
    );
    let error = dispatch(
        &mut runtime,
        &writer,
        &[BoundResource::texture(0, 0, texture)],
        [1, 1, 1],
    )
    .unwrap_err();
    assert_eq!(
        refusal(error),
        (
            0,
            0,
            StorageImageError::Format {
                declared: TextureFormat::Rgba8Unorm,
                found: TextureFormat::Rgba16Float,
            }
        )
    );
}

#[test]
fn a_texture_that_does_not_allow_storage_binding_is_refused_by_name() {
    let gpu = Gpu::new();
    let mut runtime = gpu.runtime();
    let writer = writer(&runtime);
    let uploaded = runtime
        .create_texture_2d("uploaded", [4, 4], TextureFormat::Rgba8Unorm, &[0; 64])
        .unwrap();
    let error = dispatch(
        &mut runtime,
        &writer,
        &[BoundResource::texture(0, 0, uploaded)],
        [1, 1, 1],
    )
    .unwrap_err();
    let (set, binding, found) = refusal(error);
    assert_eq!((set, binding), (0, 0));
    assert!(
        matches!(found, StorageImageError::Usage { usage } if !usage.contains(wgpu::TextureUsages::STORAGE_BINDING)),
        "{found}"
    );
}

#[test]
fn a_texture_of_another_dimension_than_the_shaders_view_is_refused_by_name() {
    let gpu = Gpu::new();
    let mut runtime = gpu.runtime();
    let writer = writer(&runtime);
    let volume = texture_for(
        &mut runtime,
        [4, 4, 4],
        TextureDimension::D3,
        TextureFormat::Rgba8Unorm,
    );
    let layers = texture_for(
        &mut runtime,
        [4, 4, 3],
        TextureDimension::D2,
        TextureFormat::Rgba8Unorm,
    );
    for (texture, found, count) in [
        (volume, TextureDimension::D3, 4),
        (layers, TextureDimension::D2, 3),
    ] {
        let error = dispatch(
            &mut runtime,
            &writer,
            &[BoundResource::texture(0, 0, texture)],
            [1, 1, 1],
        )
        .unwrap_err();
        assert_eq!(
            refusal(error),
            (
                0,
                0,
                StorageImageError::Dimension {
                    declared: TextureViewDimension::D2,
                    found,
                    layers: count,
                }
            )
        );
    }
}

#[test]
fn a_format_the_device_cannot_bind_as_storage_is_refused_when_the_program_is_built() {
    // The device is made without the feature that lets BGRA8 be a storage format.
    let gpu = Gpu::new();
    assert!(
        !gpu.device
            .features()
            .contains(wgpu::Features::BGRA8UNORM_STORAGE)
    );
    let runtime = gpu.runtime();
    let source = "
        @group(0) @binding(0) var image: texture_storage_2d<bgra8unorm, write>;
        @compute @workgroup_size(1) fn main() {
            textureStore(image, vec2<i32>(0, 0), vec4<f32>(1.0));
        }";
    let declarations = declared(
        0,
        ShaderStages::COMPUTE,
        image(
            StorageTextureAccess::WriteOnly,
            TextureFormat::Bgra8Unorm,
            TextureViewDimension::D2,
        ),
    );
    let error = runtime
        .compute_program(&kernel(source, declarations))
        .err()
        .unwrap();
    assert_eq!(
        refusal(error),
        (
            0,
            0,
            StorageImageError::Unsupported {
                format: TextureFormat::Bgra8Unorm,
                access: StorageTextureAccess::WriteOnly,
            }
        )
    );
    assert!(
        runtime.supports_storage_image(TextureFormat::Rgba8Unorm, StorageTextureAccess::WriteOnly)
    );
    assert!(
        !runtime.supports_storage_image(TextureFormat::Bgra8Unorm, StorageTextureAccess::WriteOnly)
    );
    assert!(!runtime.supports_storage_image(
        TextureFormat::Rgba8UnormSrgb,
        StorageTextureAccess::WriteOnly
    ));
}
