use crate::texture::PreparedTexture;
use wgpu::{
    BindGroupLayout, BindGroupLayoutDescriptor, BindGroupLayoutEntry, BindingType, Device,
    FilterMode, Sampler, SamplerDescriptor, ShaderStages, TextureFormat, TextureSampleType,
    TextureUsages, TextureView, TextureViewDescriptor, TextureViewDimension,
};
use worldrunner_render_gpu::census::Tracked;
use worldrunner_render_gpu::submission::SubmissionAuthority;
use worldrunner_render_gpu::texture::{
    TextureKind, TextureLayer, TextureUpload, UploadError, packed_mips,
};

/// Bind group index carrying per-frame state.
pub const FRAME_GROUP: u32 = 0;

/// Bind group index carrying per-material state.
pub const MATERIAL_GROUP: u32 = 1;

/// The neutral texel bound where a material omits an optional texture.
const PLACEHOLDER_TEXEL: [u8; 4] = [0xFF, 0xFF, 0xFF, 0xFF];

/// Builds the layout for per-frame state, matching `@group(0)` in the shader.
pub fn frame_bind_group_layout(device: &Device) -> BindGroupLayout {
    device.create_bind_group_layout(&BindGroupLayoutDescriptor {
        label: Some("frame"),
        entries: &frame_layout_entries(device),
    })
}

pub(crate) fn frame_layout_entries(device: &Device) -> Vec<BindGroupLayoutEntry> {
    let mut entries = vec![
        BindGroupLayoutEntry {
            binding: 0,
            visibility: ShaderStages::VERTEX_FRAGMENT,
            ty: BindingType::Buffer {
                ty: wgpu::BufferBindingType::Uniform,
                has_dynamic_offset: false,
                min_binding_size: None,
            },
            count: None,
        },
        BindGroupLayoutEntry {
            binding: 1,
            visibility: ShaderStages::FRAGMENT,
            ty: BindingType::Buffer {
                ty: wgpu::BufferBindingType::Uniform,
                has_dynamic_offset: false,
                min_binding_size: None,
            },
            count: None,
        },
        decal_texture_entry(2),
        decal_texture_entry(4),
        decal_texture_entry(5),
        BindGroupLayoutEntry {
            binding: 3,
            visibility: ShaderStages::FRAGMENT,
            ty: BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
            count: None,
        },
        // The previous-frame block. Binding 1 already carries the decal list, so this
        // takes the next free slot. A shader that never names it is unaffected.
        BindGroupLayoutEntry {
            binding: 6,
            visibility: ShaderStages::VERTEX_FRAGMENT,
            ty: BindingType::Buffer {
                ty: wgpu::BufferBindingType::Uniform,
                has_dynamic_offset: false,
                min_binding_size: wgpu::BufferSize::new(
                    crate::frame::temporal::PREVIOUS_FRAME_BYTES as u64,
                ),
            },
            count: None,
        },
    ];
    entries.push(BindGroupLayoutEntry {
        binding: crate::draw::local_lights::BINDING,
        visibility: ShaderStages::FRAGMENT,
        ty: BindingType::Buffer {
            ty: wgpu::BufferBindingType::Storage { read_only: true },
            has_dynamic_offset: false,
            min_binding_size: wgpu::BufferSize::new(crate::draw::local_lights::BYTES),
        },
        count: None,
    });
    entries.extend(
        crate::draw::decals::extra_bindings(&device.limits())
            .map(|(binding, _)| decal_texture_entry(binding)),
    );
    entries
}

fn decal_texture_entry(binding: u32) -> BindGroupLayoutEntry {
    BindGroupLayoutEntry {
        binding,
        visibility: ShaderStages::FRAGMENT,
        ty: BindingType::Texture {
            sample_type: TextureSampleType::Float { filterable: true },
            view_dimension: TextureViewDimension::D2Array,
            multisampled: false,
        },
        count: None,
    }
}

/// Builds the layout for per-material state, matching `@group(1)`.
///
/// The five texture bindings are declared in the order the shader declares
/// them: albedo, normal, packed roughness/metallic, ambient occlusion and
/// self-illumination.
pub fn material_bind_group_layout(device: &Device) -> BindGroupLayout {
    let mut entries = Vec::with_capacity(7);
    entries.push(BindGroupLayoutEntry {
        binding: 0,
        visibility: ShaderStages::VERTEX_FRAGMENT,
        ty: BindingType::Buffer {
            ty: wgpu::BufferBindingType::Uniform,
            has_dynamic_offset: false,
            min_binding_size: None,
        },
        count: None,
    });
    for binding in 1..=5 {
        entries.push(BindGroupLayoutEntry {
            binding,
            visibility: ShaderStages::FRAGMENT,
            ty: BindingType::Texture {
                sample_type: TextureSampleType::Float { filterable: true },
                view_dimension: TextureViewDimension::D2,
                multisampled: false,
            },
            count: None,
        });
    }
    for (binding, visibility) in [
        (8, ShaderStages::FRAGMENT),
        (9, ShaderStages::VERTEX),
        (10, ShaderStages::VERTEX),
    ] {
        entries.push(BindGroupLayoutEntry {
            binding,
            visibility,
            ty: BindingType::Texture {
                sample_type: TextureSampleType::Float { filterable: true },
                view_dimension: TextureViewDimension::D2,
                multisampled: false,
            },
            count: None,
        });
    }
    entries.push(BindGroupLayoutEntry {
        binding: 6,
        visibility: ShaderStages::VERTEX_FRAGMENT,
        ty: BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
        count: None,
    });
    entries.push(BindGroupLayoutEntry {
        binding: 7,
        visibility: ShaderStages::VERTEX_FRAGMENT,
        ty: BindingType::Buffer {
            ty: wgpu::BufferBindingType::Storage { read_only: true },
            has_dynamic_offset: false,
            min_binding_size: None,
        },
        count: None,
    });
    device.create_bind_group_layout(&BindGroupLayoutDescriptor {
        label: Some("material"),
        entries: &entries,
    })
}

/// Uploads the terrain material-index grid as an unfilterable `uint` texture.
///
/// One byte per cell is copied verbatim. The grid is the authority for which
/// material a fragment stands on, so it is never decimated on the way to the
/// GPU: decimating it here would reintroduce exactly the loss that per-fragment
/// selection exists to avoid.
pub fn upload_type_grid(
    device: &Device,
    writer: &SubmissionAuthority,
    columns: u32,
    rows: u32,
    indices: &[u8],
) -> Result<Tracked<wgpu::Texture>, UploadError> {
    let mips = packed_mips(TextureFormat::R8Uint, columns, rows, 1, indices)?;
    TextureUpload::new(
        &[TextureLayer {
            format: TextureFormat::R8Uint,
            width: columns,
            height: rows,
            mips: &mips,
        }],
        0,
        TextureKind::D2,
    )?
    .upload(device, writer, "terrain-type-grid", TextureUsages::empty())
}

pub fn upload_palette_array(
    device: &Device,
    writer: &SubmissionAuthority,
    label: &str,
    layers: &[PreparedTexture],
) -> Result<Tracked<wgpu::Texture>, UploadError> {
    let layers: Vec<_> = layers.iter().map(texture_layer).collect();
    TextureUpload::new(&layers, 0, TextureKind::Array)?.upload_counted(
        device,
        writer,
        writer.census(),
        label,
        if cfg!(test) {
            TextureUsages::COPY_SRC
        } else {
            TextureUsages::empty()
        },
    )
}

fn texture_layer<'a>(prepared: &'a PreparedTexture<'a>) -> TextureLayer<'a> {
    TextureLayer {
        format: prepared.format(),
        width: prepared.width(),
        height: prepared.height(),
        mips: prepared.mips(),
    }
}

/// The sampler materials read their textures with, at `anisotropy`.
pub(crate) fn material_sampler_descriptor(
    anisotropy: worldrunner_render_plan::TextureAnisotropy,
) -> SamplerDescriptor<'static> {
    SamplerDescriptor {
        anisotropy_clamp: anisotropy.level(),
        label: Some("material"),
        address_mode_u: wgpu::AddressMode::Repeat,
        address_mode_v: wgpu::AddressMode::Repeat,
        address_mode_w: wgpu::AddressMode::Repeat,
        mag_filter: FilterMode::Linear,
        min_filter: FilterMode::Linear,
        mipmap_filter: wgpu::MipmapFilterMode::Linear,
        ..SamplerDescriptor::default()
    }
}

/// Uploads all validated mip levels through the common resource implementation.
pub fn upload_texture(
    device: &Device,
    writer: &SubmissionAuthority,
    prepared: &PreparedTexture,
) -> Result<Tracked<wgpu::Texture>, UploadError> {
    if let Some(cube) = prepared.cube() {
        return upload_cube(device, writer, cube);
    }
    // The engine copies resident textures into the terrain material arrays it lends a game, so
    // none is uploaded twice.
    TextureUpload::new(&[texture_layer(prepared)], 0, TextureKind::D2)?.upload(
        device,
        writer,
        "material-texture",
        TextureUsages::COPY_SRC,
    )
}

/// The placeholder with its default view, which is how scene upload binds it.
pub(crate) fn placeholder_with_view(
    device: &Device,
    writer: &SubmissionAuthority,
) -> Result<(Tracked<wgpu::Texture>, TextureView), UploadError> {
    let texture = placeholder_texture(device, writer)?;
    let view = texture.create_view(&TextureViewDescriptor::default());
    Ok((texture, view))
}

/// Creates the neutral texture bound where a material omits an optional map.
pub fn placeholder_texture(
    device: &Device,
    writer: &SubmissionAuthority,
) -> Result<Tracked<wgpu::Texture>, UploadError> {
    texel_texture(device, writer, "placeholder", PLACEHOLDER_TEXEL)
}

/// A one-texel `Rgba8Unorm` texture of `texel`.
pub(crate) fn texel_texture(
    device: &Device,
    writer: &SubmissionAuthority,
    label: &'static str,
    texel: [u8; 4],
) -> Result<Tracked<wgpu::Texture>, UploadError> {
    let mips =
        packed_mips(TextureFormat::Rgba8Unorm, 1, 1, 1, &texel).expect("constant texel layout");
    TextureUpload::new(
        &[TextureLayer {
            format: TextureFormat::Rgba8Unorm,
            width: 1,
            height: 1,
            mips: &mips,
        }],
        0,
        TextureKind::D2,
    )
    .expect("constant texel layout")
    .upload(device, writer, label, TextureUsages::empty())
}

#[cfg(test)]
mod tests;

/// Builds the shared material bindings, including the scene contact heightfield.
pub(crate) fn material_group(
    device: &Device,
    layout: &BindGroupLayout,
    uniform: &wgpu::Buffer,
    textures: &[&wgpu::TextureView; 5],
    sampler: &Sampler,
    heights: &wgpu::Buffer,
) -> wgpu::BindGroup {
    extended_material_group(
        device,
        layout,
        uniform,
        MaterialTextureBindings {
            maps: *textures,
            extra: [textures[0]; 3],
        },
        sampler,
        heights,
    )
}

#[derive(Clone, Copy)]
pub(crate) struct MaterialTextureBindings<'a> {
    pub maps: [&'a wgpu::TextureView; 5],
    pub extra: [&'a wgpu::TextureView; 3],
}

pub(crate) fn extended_material_group(
    device: &Device,
    layout: &BindGroupLayout,
    uniform: &wgpu::Buffer,
    textures: MaterialTextureBindings<'_>,
    sampler: &Sampler,
    heights: &wgpu::Buffer,
) -> wgpu::BindGroup {
    let mut entries = vec![wgpu::BindGroupEntry {
        binding: 0,
        resource: uniform.as_entire_binding(),
    }];
    for (index, view) in textures.maps.iter().enumerate() {
        entries.push(wgpu::BindGroupEntry {
            binding: u32::try_from(index + 1).expect("five textures"),
            resource: wgpu::BindingResource::TextureView(view),
        });
    }
    entries.push(wgpu::BindGroupEntry {
        binding: 6,
        resource: wgpu::BindingResource::Sampler(sampler),
    });
    entries.push(wgpu::BindGroupEntry {
        binding: 7,
        resource: heights.as_entire_binding(),
    });
    for (binding, view) in [8, 9, 10].into_iter().zip(textures.extra) {
        entries.push(wgpu::BindGroupEntry {
            binding,
            resource: wgpu::BindingResource::TextureView(view),
        });
    }
    device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("material"),
        layout,
        entries: &entries,
    })
}

fn upload_cube(
    device: &Device,
    writer: &SubmissionAuthority,
    cube: &worldrunner_render_plan::SceneSpecularCube,
) -> Result<Tracked<wgpu::Texture>, UploadError> {
    let format = crate::texture::cube_format(cube);
    let faces = cube
        .bytes()
        .chunks_exact(cube.bytes().len() / 6)
        .map(|bytes| packed_mips(format, cube.size(), cube.size(), cube.mip_count(), bytes))
        .collect::<Result<Vec<_>, _>>()?;
    let layers = faces
        .iter()
        .map(|mips| TextureLayer {
            format,
            width: cube.size(),
            height: cube.size(),
            mips,
        })
        .collect::<Vec<_>>();
    TextureUpload::new(&layers, 0, TextureKind::Cube)?.upload(
        device,
        writer,
        "scene environment cube",
        TextureUsages::COPY_SRC,
    )
}
