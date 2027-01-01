use super::ContourComposite;
use crate::{Operation, PostError, Stage, StageId, StageSet, StageTarget};

pub(super) fn append(
    contour: &ContourComposite,
    device: &wgpu::Device,
    set: &mut StageSet,
    source: &wgpu::TextureView,
    output: (wgpu::TextureFormat, StageTarget),
) -> Result<(), PostError> {
    let texture = source.texture();
    validate_source(device, texture)?;
    let layout = layout(device, contour.ids.sample_count());
    let pipeline = composite_pipeline(contour, device, texture, &layout, output.0)?;
    let group = composite_inputs(contour, device, source, &layout);
    set.stages.push(Stage {
        id: StageId::new("contour composite", 0),
        label: "contour composite".into(),
        enabled: true,
        operation: Operation::Fullscreen {
            pipeline,
            groups: vec![group],
            target: output.1,
        },
    });
    set.resources.buffers.push(contour.styles.clone());
    set.resources.buffers.push(contour.frame.clone());
    Ok(())
}

fn validate_source(device: &wgpu::Device, texture: &wgpu::Texture) -> Result<(), PostError> {
    if texture.sample_count() != 1
        || texture.dimension() != wgpu::TextureDimension::D2
        || texture.depth_or_array_layers() != 1
        || texture.mip_level_count() != 1
        || !texture
            .usage()
            .contains(wgpu::TextureUsages::TEXTURE_BINDING)
        || !matches!(
            texture.format().sample_type(None, Some(device.features())),
            Some(wgpu::TextureSampleType::Float { .. })
        )
    {
        return Err(PostError::UnsupportedProfile(
            "contour source must be single-level D2 float color",
        ));
    }
    Ok(())
}

fn composite_pipeline(
    contour: &ContourComposite,
    device: &wgpu::Device,
    texture: &wgpu::Texture,
    layout: &wgpu::BindGroupLayout,
    format: wgpu::TextureFormat,
) -> Result<wgpu::RenderPipeline, PostError> {
    let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: Some("display-space contour composite"),
        source: wgpu::ShaderSource::Wgsl(shader(contour.ids.sample_count()).into()),
    });
    let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
        label: Some("contour composite"),
        bind_group_layouts: &[Some(layout)],
        immediate_size: 0,
    });
    let maximum = contour
        .table
        .styles()
        .iter()
        .flatten()
        .map(|s| s.size_micro)
        .max()
        .unwrap_or(0);
    let radius = (u64::from(maximum) * u64::from(texture.height()))
        .div_ceil(u64::from(contour.table.reference_extent()[1]) * 1_000_000);
    let radius =
        u32::try_from(radius).map_err(|_| PostError::UnsupportedProfile("contour radius"))?;
    Ok(crate::fullscreen_pipeline(
        device,
        crate::FullscreenDescriptor {
            label: Some("contour composite"),
            layout: &pipeline_layout,
            module: &module,
            vertex_entry: "vertex",
            fragment_entry: "composite",
            format,
            constants: &[
                ("WORK_WIDTH", f64::from(texture.width())),
                ("WORK_HEIGHT", f64::from(texture.height())),
                (
                    "REFERENCE_HEIGHT",
                    f64::from(contour.table.reference_extent()[1]),
                ),
                ("MAX_RADIUS", f64::from(radius)),
                ("SAMPLES", f64::from(contour.ids.sample_count())),
            ],
        },
    ))
}

fn composite_inputs(
    contour: &ContourComposite,
    device: &wgpu::Device,
    source: &wgpu::TextureView,
    layout: &wgpu::BindGroupLayout,
) -> wgpu::BindGroup {
    let ids = contour
        .ids
        .create_view(&wgpu::TextureViewDescriptor::default());
    device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("contour composite inputs"),
        layout,
        entries: &[
            wgpu::BindGroupEntry {
                binding: 0,
                resource: wgpu::BindingResource::TextureView(source),
            },
            wgpu::BindGroupEntry {
                binding: 1,
                resource: wgpu::BindingResource::TextureView(&ids),
            },
            wgpu::BindGroupEntry {
                binding: 2,
                resource: contour.styles.as_entire_binding(),
            },
            wgpu::BindGroupEntry {
                binding: 3,
                resource: contour.frame.as_entire_binding(),
            },
        ],
    })
}

pub(super) fn shader(samples: u32) -> String {
    let shader = include_str!("contour.wgsl");
    if samples == 1 {
        shader.into()
    } else {
        shader.replace(
            "var ids: texture_2d<u32>",
            "var ids: texture_multisampled_2d<u32>",
        )
    }
}

fn layout(device: &wgpu::Device, samples: u32) -> wgpu::BindGroupLayout {
    let texture = |binding, sample_type, multisampled| wgpu::BindGroupLayoutEntry {
        binding,
        visibility: wgpu::ShaderStages::FRAGMENT,
        ty: wgpu::BindingType::Texture {
            sample_type,
            view_dimension: wgpu::TextureViewDimension::D2,
            multisampled,
        },
        count: None,
    };
    let buffer = |binding, ty| wgpu::BindGroupLayoutEntry {
        binding,
        visibility: wgpu::ShaderStages::FRAGMENT,
        ty: wgpu::BindingType::Buffer {
            ty,
            has_dynamic_offset: false,
            min_binding_size: None,
        },
        count: None,
    };
    device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
        label: Some("contour integer IDs and display color"),
        entries: &[
            texture(
                0,
                wgpu::TextureSampleType::Float { filterable: false },
                false,
            ),
            texture(1, wgpu::TextureSampleType::Uint, samples > 1),
            buffer(2, wgpu::BufferBindingType::Storage { read_only: true }),
            buffer(3, wgpu::BufferBindingType::Uniform),
        ],
    })
}

#[cfg(test)]
mod tests {
    #[test]
    fn contour_shader_validates_single_and_multisample_integer_loads() {
        for samples in [1, 4] {
            let module = naga::front::wgsl::parse_str(&super::shader(samples)).unwrap();
            naga::valid::Validator::new(
                naga::valid::ValidationFlags::all(),
                naga::valid::Capabilities::all(),
            )
            .validate(&module)
            .unwrap();
        }
    }
}
