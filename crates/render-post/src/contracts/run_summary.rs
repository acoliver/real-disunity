//! The net effect on the version timeline of a packet's operations, taken as one run.
//!
//! An admitted packet's operations were validated against each other when it was compiled, so a
//! stock schedule only has to move the timeline past them. Walking them one at a time checks
//! every view and every cell once per operation; a run is checked once, however long.
use smallvec::SmallVec;

use super::buffers::{BufferRun, BufferVersions};
use super::operation_validation::Accesses;
use super::validation::{Cell, TextureAccess, Versions, aspect_cells, validate_usage};
use super::{
    AccessMode, AllocationKey, ContractError, ResourceRegistry, ResourceUse, TypedOperation,
    TypedWork,
};
use crate::plan_hash::PlanMap;

type CellState = (Option<u32>, Option<u32>);

/// What a run asks of one cell and what it leaves there.
struct CellRun {
    cell: Cell,
    /// The version the cell must hold readable when the run starts, if the run reads it first.
    reads: Option<u32>,
    /// The version of the run's first write, which the cell's last version must be below.
    first_write: Option<u32>,
    /// The state after the run's writes, once it has written the cell.
    left: Option<CellState>,
}

impl CellRun {
    fn new(cell: Cell) -> Self {
        Self {
            cell,
            reads: None,
            first_write: None,
            left: None,
        }
    }

    /// Steps the cell past `usage`. `None` when a per-usage walk would refuse it, whatever the
    /// timeline held at the start.
    fn step(&mut self, usage: &ResourceUse) -> Option<()> {
        let version = usage.view.version;
        let writes = usage.access != AccessMode::Read;
        if usage.access != AccessMode::Write {
            let before = usage.before?;
            match &self.left {
                Some(state) if state.0 != Some(before) => return None,
                Some(_) => {}
                None if self.reads.is_some_and(|read| read != before) => return None,
                None => self.reads = Some(before),
            }
            if !writes && before != version {
                return None;
            }
        }
        if !writes {
            return Some(());
        }
        match &self.left {
            Some((_, Some(last))) if version <= *last => return None,
            // The stock schedule reads a written cell's readability after each program, and
            // the summary leaves only the run's last state; they agree only while every write
            // of the cell stores or every write discards.
            Some((stored, _)) if stored.is_some() != usage.store => return None,
            Some(_) => {}
            None => self.first_write = Some(version),
        }
        self.left = Some((usage.store.then_some(version), Some(version)));
        Some(())
    }
}

/// The checks a run needs, the versions it requires, and the versions it leaves.
pub(super) struct RunSummary {
    usages: Vec<ResourceUse>,
    cells: Vec<CellRun>,
    buffers: BufferRun,
}

fn same_checks(a: &ResourceUse, b: &ResourceUse) -> bool {
    let (x, y) = (&a.view, &b.view);
    x.allocation == y.allocation
        && x.range == y.range
        && x.usage == y.usage
        && x.view.texture() == y.view.texture()
        && match (&x.lease, &y.lease) {
            (None, None) => true,
            (Some(left), Some(right)) => left.same_owner(right),
            _ => false,
        }
        && a.access == b.access
        && a.kind == b.kind
        && a.before.is_some() == b.before.is_some()
}

#[derive(Default)]
struct Builder {
    distinct: PlanMap<AllocationKey, SmallVec<[usize; 4]>>,
    usages: Vec<ResourceUse>,
    cells: PlanMap<Cell, usize>,
    runs: Vec<CellRun>,
}

impl Builder {
    fn texture(&mut self, usage: &ResourceUse) -> Option<()> {
        let seen = self.distinct.entry(usage.view.allocation).or_default();
        if !seen.iter().any(|&at| same_checks(&self.usages[at], usage)) {
            seen.push(self.usages.len());
            self.usages.push(usage.clone());
        }
        let range = &usage.view.range;
        let format = usage.view.view.texture().format();
        for mip in range.mips.clone() {
            for layer in range.layers.clone() {
                for &aspect in aspect_cells(format, range.aspect) {
                    let cell = (usage.view.allocation, mip, layer, aspect);
                    let at = *self.cells.entry(cell).or_insert_with(|| {
                        self.runs.push(CellRun::new(cell));
                        self.runs.len() - 1
                    });
                    self.runs[at].step(usage)?;
                }
            }
        }
        Some(())
    }
}

impl RunSummary {
    /// The summary of `operations` run in order, or `None` for a run that is not plainly
    /// admitted; those are walked one operation at a time.
    pub(super) fn build(operations: &[TypedOperation], accesses: &[Accesses]) -> Option<Self> {
        let mut builder = Builder::default();
        let mut buffers = BufferRun::default();
        for (operation, accesses) in operations.iter().zip(accesses) {
            if matches!(operation.work, TypedWork::Raster(_)) {
                return None;
            }
            let (textures, used) = accesses.observed(operation);
            for usage in textures {
                builder.texture(usage)?;
            }
            for usage in used {
                buffers.add(usage)?;
            }
        }
        Some(Self {
            usages: builder.usages,
            cells: builder.runs,
            buffers,
        })
    }

    /// Checks every view, usage and starting version of the run against `registry` and the
    /// timeline, then moves the timeline past it. A refusal leaves the timeline as it was.
    pub(super) fn apply(
        &self,
        registry: &ResourceRegistry,
        textures: &mut Versions,
        buffers: &mut BufferVersions,
    ) -> Result<(), ContractError> {
        for usage in &self.usages {
            let allocation = registry.checked_view(&usage.view)?;
            validate_usage(allocation, TextureAccess::from(usage))?;
        }
        self.buffers.check(registry, buffers)?;
        let mut held: Option<(AllocationKey, Option<u32>)> = None;
        for run in &self.cells {
            let initial = match held {
                Some((key, initial)) if key == run.cell.0 => initial,
                _ => {
                    let initial = registry.allocation(run.cell.0)?.initial;
                    held = Some((run.cell.0, initial));
                    initial
                }
            };
            let now = textures.cell(run.cell, initial);
            let stale = run.reads.is_some_and(|read| now.0 != Some(read))
                || run
                    .first_write
                    .is_some_and(|write| now.1.is_some_and(|last| write <= last));
            if stale {
                return Err(ContractError::Producer(run.cell.0));
            }
        }
        for run in &self.cells {
            if let Some(state) = run.left {
                textures.set_cell(run.cell, state);
            }
        }
        self.buffers.apply(buffers);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::Builder;
    use crate::contracts::{
        ResourceLifetime, ResourceRegistry, ResourceUse, Semantic, TextureRange, UseKind,
    };

    /// Two writes of one cell at versions 1 and 2, the second storing as `second_stores`.
    fn summarised(first_stores: bool, second_stores: bool) -> bool {
        let (device, _queue) = wgpu::Device::noop(&wgpu::DeviceDescriptor::default());
        let texture = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("run summary fixture"),
            size: wgpu::Extent3d {
                width: 4,
                height: 4,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Rgba8Unorm,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
            view_formats: &[],
        });
        let mut registry = ResourceRegistry::default();
        let key = registry
            .import(
                &texture,
                ResourceLifetime::FrameLocal,
                Semantic::LinearColor,
                None,
                &[],
            )
            .unwrap();
        let write = |version, store| {
            let view = registry
                .view(
                    key,
                    TextureRange::single(0, 0, wgpu::TextureAspect::All),
                    version,
                )
                .unwrap();
            ResourceUse {
                store,
                ..ResourceUse::write(view, UseKind::Attachment)
            }
        };
        let mut builder = Builder::default();
        builder.texture(&write(1, first_stores)).is_some()
            && builder.texture(&write(2, second_stores)).is_some()
    }

    #[test]
    fn a_run_whose_writes_of_a_cell_all_store_or_all_discard_is_summarised() {
        assert!(summarised(true, true));
        assert!(summarised(false, false));
    }

    #[test]
    fn a_run_that_changes_whether_a_cell_is_stored_is_walked_one_operation_at_a_time() {
        assert!(!summarised(true, false));
        assert!(!summarised(false, true));
    }
}
