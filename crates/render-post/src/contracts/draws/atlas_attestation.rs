use std::ops::Range;

pub(super) struct DescriptorFacts<'a> {
    pub targets: &'a [Option<wgpu::ColorTargetState>],
    pub has_depth_stencil: bool,
    pub primitive: wgpu::PrimitiveState,
    pub multisample: wgpu::MultisampleState,
    pub vertex_layout_count: usize,
    pub binding_count: usize,
    pub vertex_buffer_count: usize,
    pub has_index_buffer: bool,
    pub base_vertex: i32,
    pub vertex_range: Range<u32>,
    pub instance_range: Range<u32>,
    pub has_pass_overrides: bool,
}

impl DescriptorFacts<'_> {
    pub fn matches(&self) -> bool {
        matches!(self.targets, [Some(target)]
            if target.format == wgpu::TextureFormat::Rgba8UnormSrgb
                && target.write_mask == wgpu::ColorWrites::ALL
                && target.blend.is_none())
            && !self.has_depth_stencil
            && self.primitive == wgpu::PrimitiveState::default()
            && self.multisample.count == 1
            && self.multisample.mask == u64::MAX
            && !self.multisample.alpha_to_coverage_enabled
            && self.vertex_layout_count == 0
            && self.binding_count == 0
            && self.vertex_buffer_count == 0
            && !self.has_index_buffer
            && self.base_vertex == 0
            && self.vertex_range == (0..3)
            && self.instance_range == (0..1)
            && !self.has_pass_overrides
    }
}
