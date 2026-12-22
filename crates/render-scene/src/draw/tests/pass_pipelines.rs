use super::*;
use crate::pipeline::PipelineKey;
use std::cell::OnceCell;

/// The object pipelines of one geometry pass, indexed as [`PipelineKey::ALL`].
///
/// Each variant is built when a draw first selects it. A scene here uses one or two of the 32,
/// and compiling the rest took most of the time these tests hold the scene session.
pub(super) struct PassPipelines {
    device: Device,
    module: wgpu::ShaderModule,
    layout: wgpu::PipelineLayout,
    entry: String,
    color: bool,
    built: [OnceCell<wgpu::RenderPipeline>; PipelineKey::ALL.len()],
}

impl PassPipelines {
    pub(super) fn new(
        device: &Device,
        layouts: &ScenePipelines,
        source: &str,
        entry: &str,
        color: bool,
    ) -> Self {
        let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: None,
            source: wgpu::ShaderSource::Wgsl(source.into()),
        });
        let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: None,
            bind_group_layouts: &[
                Some(layouts.frame_layout()),
                Some(layouts.material_layout()),
            ],
            immediate_size: 0,
        });
        Self {
            device: device.clone(),
            module,
            layout,
            entry: entry.to_owned(),
            color,
            built: std::array::from_fn(|_| OnceCell::new()),
        }
    }

    pub(super) fn color(&self) -> bool {
        self.color
    }

    fn build(&self, key: PipelineKey) -> wgpu::RenderPipeline {
        let vertices = crate::geometry::vertex_attributes();
        let instances = crate::geometry::draw_instance_attributes();
        let targets = [Some(wgpu::ColorTargetState {
            format: COLOR_FORMAT,
            blend: None,
            write_mask: wgpu::ColorWrites::ALL,
        })];
        crate::renderer::build(
            &self.device,
            key,
            &self.layout,
            &crate::renderer::vertex_buffers(&vertices, &instances),
            crate::renderer::ObjectTarget {
                samples: 1,
                front_face: wgpu::FrontFace::Ccw,
                depth: crate::renderer::depth::DepthMode::Independent,
            },
            wgpu::FragmentState {
                module: &self.module,
                entry_point: Some(&self.entry),
                compilation_options: wgpu::PipelineCompilationOptions::default(),
                targets: if self.color { &targets } else { &[] },
            },
        )
    }
}

impl std::ops::Index<usize> for PassPipelines {
    type Output = wgpu::RenderPipeline;

    fn index(&self, index: usize) -> &Self::Output {
        self.built[index].get_or_init(|| self.build(PipelineKey::ALL[index]))
    }
}
