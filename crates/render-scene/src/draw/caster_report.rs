use wgpu::Buffer;
use worldrunner_render_plan::MeshHandle;

use crate::instances::BatchKey;
use crate::object::program::Context;

use super::SceneGpu;
use super::lod_material::{Draw, DrawSink};
use super::visibility::SelectedRange;

/// How an object draw writes its shadow depth.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum ShadowCasterStage {
    /// The engine's depth-only pipeline omits fragment shading.
    DepthOnly,
    /// A fragment stage remains for coverage, fade, or material behavior.
    Fragment,
    /// A declared game program owns the draw's stages.
    GameProgram,
}

/// One mesh, LOD and stage's recorded shadow draws.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ShadowCasterRow {
    /// Mesh table index of the caster.
    pub mesh: MeshHandle,
    /// LOD level whose indices the draw used.
    pub level: usize,
    /// Pipeline stage classification.
    pub stage: ShadowCasterStage,
    /// Indexed draw calls recorded for this row.
    pub calls: u64,
    /// Submitted instances before per-instance GPU culling.
    pub instances: u64,
    /// Indexed triangles submitted for this row.
    pub triangles: u64,
}

/// Object shadow draws, grouped by the four shadow cascades.
///
/// Each cascade describes its last recorded draw, including when a cached cascade was not
/// refreshed in the current frame. Rows exclude terrain; their counts therefore differ from
/// `shadow_cascades` by terrain draws. Instance counts are submitted values before GPU culling.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ShadowCasterReport {
    /// Object rows for cascades in near-to-far order.
    pub cascades: [Vec<ShadowCasterRow>; 4],
}

impl ShadowCasterRow {
    fn add(&mut self, instances: u64, indices: u32) {
        self.calls += 1;
        self.instances += instances;
        self.triangles += u64::from(indices / 3) * instances;
    }
}

fn merge_rows(rows: &mut Vec<ShadowCasterRow>) {
    rows.sort_by_key(|row| (row.mesh, row.level, row.stage));
    let mut merged: Vec<ShadowCasterRow> = Vec::with_capacity(rows.len());
    for row in rows.drain(..) {
        if let Some(last) = merged
            .last_mut()
            .filter(|last| (last.mesh, last.level, last.stage) == (row.mesh, row.level, row.stage))
        {
            last.calls += row.calls;
            last.instances += row.instances;
            last.triangles += row.triangles;
        } else {
            merged.push(row);
        }
    }
    *rows = merged;
}

/// Instances per (batch, LOD) group, in the order compaction builds its groups.
fn report_group_counts(ranges: &[SelectedRange]) -> Vec<(BatchKey, usize, u32)> {
    let mut ordered = ranges.to_vec();
    ordered.sort_by_key(|range| (range.key, range.lod, range.slots.start));
    let mut groups: Vec<(BatchKey, usize, u32)> = Vec::new();
    for range in &ordered {
        let instances = range.slots.end - range.slots.start;
        if let Some(group) = groups
            .last_mut()
            .filter(|group| group.0 == range.key && group.1 == range.lod)
        {
            group.2 += instances;
        } else {
            groups.push((range.key, range.lod, instances));
        }
    }
    groups
}

impl SceneGpu {
    /// The ranges a view last drew: its compacted groups while they match what was published,
    /// otherwise the published ranges.
    fn report_ranges(&self, view: usize, published: &[SelectedRange]) -> Vec<SelectedRange> {
        let resident = self.views[view].compaction.committed.read();
        let expected = report_group_counts(published);
        let matches = expected.len() == resident.groups.len()
            && expected
                .iter()
                .zip(resident.groups.iter())
                .all(|(expected, group)| {
                    expected.0 == group.key
                        && expected.1 == group.lod
                        && expected.2 == group.slots.end - group.slots.start
                });
        if matches {
            resident.groups.to_vec()
        } else {
            published.to_vec()
        }
    }

    /// Walks each cascade's last selection as its recording does, with a sink that counts.
    pub(crate) fn shadow_caster_report(&self, context: &Context) -> ShadowCasterReport {
        let mut report = ShadowCasterReport::default();
        for (index, cascade) in report.cascades.iter_mut().enumerate() {
            let view = index + 1;
            let selection = self.views[view].published.read().clone();
            let ranges = self.report_ranges(view, &selection.ranges);
            for range in &ranges {
                let mut sink = CountingSink::new(self, context, range);
                let mut drawn = super::ObjectDraws::new(super::ObjectRecording::Ranged);
                if self.uses_stock_mesh_alpha() {
                    self.record_lod_draws::<true>(&mut sink, range, &mut drawn);
                } else {
                    self.record_lod_draws::<false>(&mut sink, range, &mut drawn);
                }
                cascade.extend(sink.rows);
            }
            merge_rows(cascade);
        }
        report
    }
}

/// Counts the draws of one range instead of recording them.
struct CountingSink<'a> {
    gpu: &'a SceneGpu,
    context: &'a Context,
    mesh: MeshHandle,
    rows: Vec<ShadowCasterRow>,
}

impl<'a> CountingSink<'a> {
    fn new(gpu: &'a SceneGpu, context: &'a Context, range: &SelectedRange) -> Self {
        Self {
            gpu,
            context,
            mesh: MeshHandle::from_raw(
                u32::try_from(range.key.1).expect("mesh handles are 32-bit table indices"),
            ),
            rows: Vec::new(),
        }
    }
}

impl DrawSink for CountingSink<'_> {
    fn instances(&mut self, _: &Buffer, _: Option<&Buffer>, _: Option<&Buffer>) {}
    fn vertices(&mut self, _: &Buffer) {}
    fn indices(&mut self, _: &Buffer) {}

    fn accepts(&self, material: usize) -> bool {
        self.gpu.objects.accepts(self.context, material)
    }

    fn draws_engine(&self) -> bool {
        !self.context.is_gbuffer()
    }

    fn draws_declared(&self, format: u16) -> bool {
        self.gpu.objects.draws_declared(self.context, format)
    }

    fn draw(&mut self, draw: Draw) {
        let (pipeline, _) = self.gpu.objects.recorded_as(
            self.context,
            draw.pipeline,
            draw.material,
            draw.uses_depth_only_pipeline(),
        );
        let stage = if draw.declared.is_some() {
            ShadowCasterStage::GameProgram
        } else if crate::pipeline::depth_only(pipeline) {
            ShadowCasterStage::DepthOnly
        } else {
            ShadowCasterStage::Fragment
        };
        let indices = draw.indices.end - draw.indices.start;
        let instances = u64::from(draw.instances.end - draw.instances.start);
        let row = self
            .rows
            .iter_mut()
            .find(|row| row.mesh == self.mesh && row.level == draw.level && row.stage == stage);
        if let Some(row) = row {
            row.add(instances, indices);
        } else {
            let mut row = ShadowCasterRow {
                mesh: self.mesh,
                level: draw.level,
                stage,
                calls: 0,
                instances: 0,
                triangles: 0,
            };
            row.add(instances, indices);
            self.rows.push(row);
        }
    }
}
