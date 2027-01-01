use crate::*;
use worldrunner_render_plan::{SceneContourStyle, SceneContours};

pub(super) struct Rig {
    pub chain: PostChain<CopyOutput>,
    pub ids: wgpu::Texture,
    pub source_pattern: bool,
    output: wgpu::Texture,
}

pub(super) fn table(style: SceneContourStyle) -> SceneContours {
    let mut styles = vec![None; 256];
    styles[1] = Some(style);
    SceneContours::new([32, 24], styles).unwrap()
}

pub(super) fn pixel(bytes: &[u8], width: usize, x: i32, y: i32) -> [u8; 4] {
    let index = (usize::try_from(y).unwrap() * width + usize::try_from(x).unwrap()) * 4;
    bytes[index..index + 4].try_into().unwrap()
}

impl Rig {
    fn pattern_pipeline(&self, device: &wgpu::Device) -> wgpu::RenderPipeline {
        let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("contour nonuniform color and alpha"),
            source: wgpu::ShaderSource::Wgsl(include_str!("pattern.wgsl").into()),
        });
        let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: None,
            bind_group_layouts: &[],
            immediate_size: 0,
        });
        fullscreen_pipeline(
            device,
            FullscreenDescriptor {
                label: None,
                layout: &layout,
                module: &module,
                vertex_entry: "vertex",
                fragment_entry: "fragment",
                format: self.chain.targets().config().format,
                constants: &[],
            },
        )
    }

    pub fn new(
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        render: [u32; 2],
        output: [u32; 2],
        samples: u32,
    ) -> Self {
        let chain = PostChain::new(
            device,
            &worldrunner_render_gpu::census::MemoryCensus::new(),
            FrameConfig::new(output, wgpu::TextureFormat::Rgba16Float, 1)
                .with_render_extent(render),
            Resources::default(),
            CopyOutput::new(device, wgpu::TextureFormat::Rgba8UnormSrgb),
            crate::SceneDepth::Independent,
        )
        .unwrap();
        let output = color_texture(
            device,
            "contour fixture output",
            output,
            wgpu::TextureFormat::Rgba8UnormSrgb,
        );
        let ids = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("contour fixture IDs"),
            size: crate::targets::extent(render),
            mip_level_count: 1,
            sample_count: samples,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::R8Uint,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::RENDER_ATTACHMENT,
            view_formats: &[],
        });
        let mut rig = Self {
            chain,
            ids,
            source_pattern: false,
            output,
        };
        rig.write_ids(device, queue, false);
        rig
    }

    pub fn activate(&mut self, device: &wgpu::Device, table: &SceneContours) {
        self.chain
            .set_contours(device, Some(&self.ids), table)
            .unwrap();
    }

    fn id_pipeline(&self, device: &wgpu::Device, two: bool) -> wgpu::RenderPipeline {
        let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("synthetic contour quad IDs"),
            source: wgpu::ShaderSource::Wgsl(include_str!("ids.wgsl").into()),
        });
        device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("sample-frequency integer fixture"),
            layout: None,
            vertex: wgpu::VertexState {
                module: &module,
                entry_point: Some("vertex"),
                compilation_options: wgpu::PipelineCompilationOptions {
                    constants: &[
                        ("WIDTH", f64::from(self.ids.width())),
                        (
                            "HALF_EDGE",
                            f64::from(u8::from(self.ids.sample_count() > 1)) * 0.5,
                        ),
                    ],
                    ..Default::default()
                },
                buffers: &[],
            },
            fragment: Some(wgpu::FragmentState {
                module: &module,
                entry_point: Some("fragment"),
                compilation_options: wgpu::PipelineCompilationOptions {
                    constants: &[
                        ("WIDTH", f64::from(self.ids.width())),
                        ("TWO_IDS", f64::from(u8::from(two))),
                    ],
                    ..Default::default()
                },
                targets: &[Some(wgpu::TextureFormat::R8Uint.into())],
            }),
            primitive: wgpu::PrimitiveState::default(),
            depth_stencil: None,
            multisample: wgpu::MultisampleState {
                count: self.ids.sample_count(),
                ..Default::default()
            },
            multiview_mask: None,
            cache: None,
        })
    }

    pub fn write_ids(&mut self, device: &wgpu::Device, queue: &wgpu::Queue, two: bool) {
        let pipeline = self.id_pipeline(device, two);
        let authority = crate::test_authority(queue);
        let mut encoder = authority.begin(device).unwrap();
        let view = self
            .ids
            .create_view(&wgpu::TextureViewDescriptor::default());
        {
            // A geometric edge lets the rasterizer generate the actual MSAA sample coverage.
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("synthetic contour IDs"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &view,
                    depth_slice: None,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT),
                        store: wgpu::StoreOp::Store,
                    },
                })],
                ..Default::default()
            });
            pass.set_pipeline(&pipeline);
            pass.draw(0..6, 0..1);
        }
        encoder.finish().submit().unwrap();
    }

    pub fn draw(
        &self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        clock: u32,
        jitter: [f32; 2],
    ) -> Vec<u8> {
        let authority = crate::test_authority(queue);
        let mut encoder = authority.begin(device).unwrap();
        if let Some(contour) = self.chain.contour_composite() {
            contour
                .prepare(device, &mut encoder, clock, jitter)
                .unwrap();
        }
        let pattern = self.source_pattern.then(|| self.pattern_pipeline(device));
        {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: self.chain.targets().scene(),
                    depth_slice: None,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(wgpu::Color::BLACK),
                        store: wgpu::StoreOp::Store,
                    },
                })],
                ..Default::default()
            });
            if let Some(pattern) = &pattern {
                pass.set_pipeline(pattern);
                pass.draw(0..3, 0..1);
            }
        }
        self.chain.encode(
            &mut encoder,
            &self
                .output
                .create_view(&wgpu::TextureViewDescriptor::default()),
        );
        encoder.finish().submit().unwrap();
        Readback::new(
            device,
            &worldrunner_render_gpu::census::MemoryCensus::new(),
            FrameConfig::new(
                [self.output.width(), self.output.height()],
                self.output.format(),
                1,
            ),
            1024 * 1024,
        )
        .unwrap()
        .read(device, &authority, &self.output)
        .unwrap()
    }
}
