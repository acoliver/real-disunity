//! Records program draws while omitting state already set on the pass.

use std::collections::BTreeMap;

use crate::batch::PassCommands;
use crate::external_group::ExternalGroup;
use crate::packet::{PreparedGeometry, PreparedProgramDraw, RecordableDraw};

/// Validated dynamic offsets for a prepared draw.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct DrawOffsets(());

impl DrawOffsets {
    /// No dynamic bindings are used by current program draws.
    pub const NONE: Self = Self(());
}

/// Commands emitted by one [`ProgramPass`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct RecordCounts {
    pub draws: usize,
    pub pipelines_set: usize,
    pub groups_set: usize,
    pub groups_skipped: usize,
    pub buffers_set: usize,
}

/// One recording scope that remembers state already set on its pass.
pub struct ProgramPass<'p, P: PassCommands + ?Sized> {
    pass: &'p mut P,
    pipeline: Option<wgpu::RenderPipeline>,
    groups: BTreeMap<u32, (wgpu::BindGroup, Vec<u32>)>,
    vertices: BTreeMap<u32, wgpu::Buffer>,
    index: Option<(wgpu::Buffer, wgpu::IndexFormat)>,
    counts: RecordCounts,
}

impl<'p, P: PassCommands + ?Sized> ProgramPass<'p, P> {
    pub fn new(pass: &'p mut P) -> Self {
        Self {
            pass,
            pipeline: None,
            groups: BTreeMap::new(),
            vertices: BTreeMap::new(),
            index: None,
            counts: RecordCounts::default(),
        }
    }

    pub fn bind_external(&mut self, group: &ExternalGroup) {
        self.bind_group(group.set, &group.group, &[]);
    }

    pub fn record(&mut self, draw: &PreparedProgramDraw, offsets: &DrawOffsets) {
        assert_eq!(
            offsets,
            &DrawOffsets::NONE,
            "offsets were not checked for this draw"
        );
        self.record_inner(&draw.draw);
    }

    pub(crate) fn record_inner(&mut self, draw: &RecordableDraw) {
        let bound = &draw.bound;
        if self.pipeline.as_ref() != Some(&bound.pipeline) {
            self.pass.set_pipeline(&bound.pipeline);
            self.pipeline = Some(bound.pipeline.clone());
            self.counts.pipelines_set += 1;
        }
        for (set, group) in &bound.groups {
            self.bind_group(*set, group, &[]);
        }
        let geometry = &draw.geometry;
        for (slot, buffer) in (0_u32..).zip(&geometry.vertex_buffers) {
            if self.vertices.get(&slot) != Some(buffer) {
                self.pass.set_vertex_buffer(slot, buffer);
                self.vertices.insert(slot, buffer.clone());
                self.counts.buffers_set += 1;
            }
        }
        match &geometry.geometry {
            PreparedGeometry::Vertices { first, count } => self
                .pass
                .draw(*first..*first + *count, geometry.instances.clone()),
            PreparedGeometry::Indexed {
                buffer,
                format,
                first,
                count,
                base_vertex,
            } => {
                if self.index.as_ref() != Some(&(buffer.clone(), *format)) {
                    self.pass.set_index_buffer(buffer, *format);
                    self.index = Some((buffer.clone(), *format));
                    self.counts.buffers_set += 1;
                }
                self.pass.draw_indexed(
                    *first..*first + *count,
                    *base_vertex,
                    geometry.instances.clone(),
                );
            }
        }
        self.counts.draws += 1;
    }

    pub fn counts(&self) -> RecordCounts {
        self.counts
    }

    fn bind_group(&mut self, set: u32, group: &wgpu::BindGroup, offsets: &[u32]) {
        if self
            .groups
            .get(&set)
            .is_some_and(|(current, current_offsets)| {
                current == group && current_offsets == offsets
            })
        {
            self.counts.groups_skipped += 1;
        } else {
            self.pass.set_bind_group(set, group, offsets);
            self.groups.insert(set, (group.clone(), offsets.to_vec()));
            self.counts.groups_set += 1;
        }
    }
}

#[cfg(test)]
mod tests {
    use std::ops::Range;

    use super::*;
    use crate::batch::{GeometryDraw, VertexLayoutId};
    use crate::packet::{Bound, RecordableDraw, TargetSignature};

    type DrawState = (
        wgpu::RenderPipeline,
        BTreeMap<u32, wgpu::BindGroup>,
        BTreeMap<u32, wgpu::Buffer>,
        Option<(wgpu::Buffer, wgpu::IndexFormat)>,
    );

    #[derive(Default)]
    struct Log {
        pipeline: Option<wgpu::RenderPipeline>,
        groups: BTreeMap<u32, wgpu::BindGroup>,
        vertices: BTreeMap<u32, wgpu::Buffer>,
        index: Option<(wgpu::Buffer, wgpu::IndexFormat)>,
        states: Vec<DrawState>,
        commands: usize,
    }

    impl PassCommands for Log {
        fn set_pipeline(&mut self, pipeline: &wgpu::RenderPipeline) {
            self.pipeline = Some(pipeline.clone());
            self.commands += 1;
        }
        fn set_bind_group(&mut self, set: u32, group: &wgpu::BindGroup, _: &[u32]) {
            self.groups.insert(set, group.clone());
            self.commands += 1;
        }
        fn set_vertex_buffer(&mut self, slot: u32, buffer: &wgpu::Buffer) {
            self.vertices.insert(slot, buffer.clone());
            self.commands += 1;
        }
        fn set_index_buffer(&mut self, buffer: &wgpu::Buffer, format: wgpu::IndexFormat) {
            self.index = Some((buffer.clone(), format));
            self.commands += 1;
        }
        fn draw(&mut self, _: Range<u32>, _: Range<u32>) {
            self.snapshot();
        }
        fn draw_indexed(&mut self, _: Range<u32>, _: i32, _: Range<u32>) {
            self.snapshot();
        }
        fn draw_indexed_indirect(&mut self, _: &wgpu::Buffer, _: u64) {
            self.snapshot();
        }
    }

    impl Log {
        fn snapshot(&mut self) {
            self.states.push((
                self.pipeline.clone().expect("pipeline set"),
                self.groups.clone(),
                self.vertices.clone(),
                self.index.clone(),
            ));
            self.commands += 1;
        }
    }

    fn pipeline(device: &wgpu::Device, module: &wgpu::ShaderModule) -> wgpu::RenderPipeline {
        device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("record state test"),
            layout: None,
            vertex: wgpu::VertexState {
                module,
                entry_point: Some("vs"),
                compilation_options: wgpu::PipelineCompilationOptions::default(),
                buffers: &[],
            },
            fragment: Some(wgpu::FragmentState {
                module,
                entry_point: Some("fs"),
                compilation_options: wgpu::PipelineCompilationOptions::default(),
                targets: &[Some(wgpu::TextureFormat::Rgba8Unorm.into())],
            }),
            primitive: wgpu::PrimitiveState::default(),
            depth_stencil: None,
            multisample: wgpu::MultisampleState::default(),
            multiview_mask: None,
            cache: None,
        })
    }

    fn draw(
        pipeline: wgpu::RenderPipeline,
        group: wgpu::BindGroup,
        vertex: wgpu::Buffer,
        index: wgpu::Buffer,
    ) -> RecordableDraw {
        RecordableDraw {
            bound: Bound {
                signature: TargetSignature::new(&[wgpu::TextureFormat::Rgba8Unorm], None, 1)
                    .unwrap(),
                pipeline,
                groups: vec![(0, group)],
                external: vec![],
            },
            geometry: GeometryDraw {
                layout: VertexLayoutId::of(&[]),
                vertex_buffers: vec![vertex],
                geometry: PreparedGeometry::Indexed {
                    buffer: index,
                    format: wgpu::IndexFormat::Uint16,
                    first: 0,
                    count: 3,
                    base_vertex: 0,
                },
                instances: 0..1,
            },
        }
    }

    const SHADER: &str = "@vertex fn vs(@builtin(vertex_index) i: u32) -> @builtin(position) vec4<f32> { return vec4<f32>(f32(i), 0.0, 0.0, 1.0); } @fragment fn fs() -> @location(0) vec4<f32> { return vec4<f32>(1.0); }";

    fn group(device: &wgpu::Device, label: &str) -> wgpu::BindGroup {
        let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("empty"),
            entries: &[],
        });
        device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some(label),
            layout: &layout,
            entries: &[],
        })
    }

    fn buffer(device: &wgpu::Device, label: &str) -> wgpu::Buffer {
        device.create_buffer(&wgpu::BufferDescriptor {
            label: Some(label),
            size: 16,
            usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::INDEX,
            mapped_at_creation: false,
        })
    }

    /// Two equal draws, one with another group and vertex buffer, and one with another pipeline
    /// and index buffer; also the group the first draw binds.
    fn changing_draws(device: &wgpu::Device) -> ([RecordableDraw; 4], wgpu::BindGroup) {
        let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("record test"),
            source: wgpu::ShaderSource::Wgsl(SHADER.into()),
        });
        let pipe_a = pipeline(device, &module);
        let pipe_b = pipeline(device, &module);
        let group_a = group(device, "group a");
        let vertex_a = buffer(device, "vertex a");
        let index_a = buffer(device, "index a");
        let first = || {
            draw(
                pipe_a.clone(),
                group_a.clone(),
                vertex_a.clone(),
                index_a.clone(),
            )
        };
        let draws = [
            first(),
            first(),
            draw(
                pipe_a.clone(),
                group(device, "group b"),
                buffer(device, "vertex b"),
                index_a.clone(),
            ),
            draw(
                pipe_b,
                group_a.clone(),
                vertex_a.clone(),
                buffer(device, "index b"),
            ),
        ];
        (draws, group_a)
    }

    #[test]
    fn program_pass_elides_equal_state_and_preserves_state_at_each_draw() {
        let (device, _) = wgpu::Device::noop(&wgpu::DeviceDescriptor::default());
        let (draws, group_a) = changing_draws(&device);
        let mut log = Log::default();
        let mut recording = ProgramPass::new(&mut log);
        for draw in &draws {
            recording.record_inner(draw);
        }
        let external = ExternalGroup {
            set: 1,
            group: group_a,
        };
        recording.bind_external(&external);
        recording.record_inner(&draws[1]);
        let counts = recording.counts();
        assert_eq!(counts.draws, 5);
        assert_eq!(counts.pipelines_set, 3);
        assert_eq!(counts.groups_set, 4);
        assert_eq!(counts.groups_skipped, 2);
        assert_eq!(counts.buffers_set, 6);
        assert_eq!(log.states.len(), draws.len() + 1);
        assert_eq!(log.states[0].0, draws[0].bound.pipeline);
        assert_eq!(log.states[1], log.states[0]);
        assert_eq!(log.states[2].0, draws[2].bound.pipeline);
        assert_eq!(log.states[2].1[&0], draws[2].bound.groups[0].1);
        assert_eq!(log.states[3].0, draws[3].bound.pipeline);
        assert_eq!(
            log.states[3].3.as_ref().unwrap().0,
            match &draws[3].geometry.geometry {
                PreparedGeometry::Indexed { buffer, .. } => buffer.clone(),
                PreparedGeometry::Vertices { .. } => unreachable!(),
            }
        );
        assert_eq!(log.states[4].1[&1], external.group);
        assert_eq!(log.commands, 18);
    }
}
