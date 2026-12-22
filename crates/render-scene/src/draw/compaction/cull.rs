#[cfg(test)]
static CULLING_ENABLED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(true);

#[cfg(test)]
pub(crate) fn set_enabled(enabled: bool) {
    CULLING_ENABLED.store(enabled, std::sync::atomic::Ordering::Relaxed);
}

#[cfg(test)]
pub(super) fn enabled() -> bool {
    CULLING_ENABLED.load(std::sync::atomic::Ordering::Relaxed)
}

use wgpu::{Buffer, ComputePipeline};
use worldrunner_render_post::PrepareContext;

const SOURCE: &str = include_str!("../../shader/cascade_cull.wgsl");
const WORKGROUP_SIZE: u32 = 64;

pub(super) struct CullingBuffers<'a> {
    pub instances: &'a Buffer,
    pub bounds: &'a Buffer,
    pub groups: &'a Buffer,
    pub arguments: &'a Buffer,
    pub output: &'a Buffer,
    pub matrix: glam::Mat4,
    pub instance_count: u32,
    pub group_count: u32,
}

fn pipeline(device: &wgpu::Device) -> (wgpu::BindGroupLayout, ComputePipeline) {
    let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
        label: Some("cascade instance culling"),
        entries: &[
            storage(0, true),
            storage(1, true),
            storage(2, true),
            wgpu::BindGroupLayoutEntry {
                binding: 3,
                visibility: wgpu::ShaderStages::COMPUTE,
                ty: wgpu::BindingType::Buffer {
                    ty: wgpu::BufferBindingType::Uniform,
                    has_dynamic_offset: false,
                    min_binding_size: None,
                },
                count: None,
            },
            storage(4, false),
            storage(5, false),
        ],
    });
    let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: Some("cascade instance culling"),
        source: wgpu::ShaderSource::Wgsl(SOURCE.into()),
    });
    let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
        label: Some("cascade instance culling"),
        bind_group_layouts: &[Some(&layout)],
        immediate_size: 0,
    });
    let pipeline = device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
        label: Some("cascade instance culling"),
        layout: Some(&pipeline_layout),
        module: &module,
        entry_point: Some("cull_cascade"),
        compilation_options: wgpu::PipelineCompilationOptions::default(),
        cache: None,
    });
    (layout, pipeline)
}

fn storage(binding: u32, read_only: bool) -> wgpu::BindGroupLayoutEntry {
    wgpu::BindGroupLayoutEntry {
        binding,
        visibility: wgpu::ShaderStages::COMPUTE,
        ty: wgpu::BindingType::Buffer {
            ty: wgpu::BufferBindingType::Storage { read_only },
            has_dynamic_offset: false,
            min_binding_size: None,
        },
        count: None,
    }
}

pub(super) fn dispatch(context: &mut PrepareContext<'_>, buffers: &CullingBuffers<'_>) {
    let device = context.device().clone();
    let (layout, pipeline) = pipeline(&device);
    let mut parameter_bytes = Vec::with_capacity(80);
    for value in buffers.matrix.to_cols_array() {
        parameter_bytes.extend_from_slice(&value.to_le_bytes());
    }
    for count in [buffers.instance_count, buffers.group_count, 0, 0] {
        parameter_bytes.extend_from_slice(&count.to_le_bytes());
    }
    let parameters = device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("cascade culling parameters"),
        size: 80,
        usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    });
    context.upload_buffer(&parameters, 0, &parameter_bytes);
    let entries = [
        binding(0, buffers.instances),
        binding(1, buffers.bounds),
        binding(2, buffers.groups),
        binding(3, &parameters),
        binding(4, buffers.arguments),
        binding(5, buffers.output),
    ];
    let group = device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("cascade instance culling"),
        layout: &layout,
        entries: &entries,
    });
    context.dispatch(
        "cascade instance culling",
        &pipeline,
        &group,
        [buffers.instance_count.div_ceil(WORKGROUP_SIZE), 1, 1],
    );
}

fn binding(binding: u32, buffer: &Buffer) -> wgpu::BindGroupEntry<'_> {
    wgpu::BindGroupEntry {
        binding,
        resource: buffer.as_entire_binding(),
    }
}

#[cfg(test)]
pub(crate) fn outside_clip(matrix: glam::Mat4, bounds: [glam::Vec3; 2]) -> bool {
    let corners = (0..8).map(|index| {
        let point = glam::Vec3::new(
            if index & 1 == 0 {
                bounds[0].x
            } else {
                bounds[1].x
            },
            if index & 2 == 0 {
                bounds[0].y
            } else {
                bounds[1].y
            },
            if index & 4 == 0 {
                bounds[0].z
            } else {
                bounds[1].z
            },
        );
        matrix * point.extend(1.0)
    });
    let mut outside = [true; 5];
    for point in corners {
        outside[0] &= point.x < -point.w;
        outside[1] &= point.x > point.w;
        outside[2] &= point.y < -point.w;
        outside[3] &= point.y > point.w;
        outside[4] &= point.z > point.w;
    }
    outside.into_iter().any(|outside| outside)
}
