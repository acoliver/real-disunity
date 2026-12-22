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
