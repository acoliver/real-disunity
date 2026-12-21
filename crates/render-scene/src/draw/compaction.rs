//! Per-view compaction of the selected instance records into one vertex buffer.
//!
//! A selection is a list of short slot ranges per (batch, LOD). Drawing each range separately
//! costs a vertex buffer binding and an indexed draw per material slot, which dominates encoding
//! on large retained scenes. Compaction gathers the selected records, ordered by (batch, LOD, slot),
//! into a buffer owned by the view, so each (batch, LOD) group becomes one instanced draw.
//!
//! The gather is one compute dispatch per view, staged only when the compaction key changes. It
//! reads a scene-wide mirror of the gathered batches (see [`mirror`]) through a list of runs
//! uploaded into a buffer the view reuses, so recording a moved view costs one upload and one
//! dispatch however fragmented its selection is. Preparation overwrites the view buffer in place
//! and a cancelled frame discards its encoder, so the committed state stays exact. Within one transaction a draw may use the compacted
//! groups only when that transaction prepared the view with the draw's key, or prepared nothing
//! for the view and the committed key equals the draw's key.
//!
//! Skinned batches gather like rigid ones: the mirror and the view buffers have a skin half with
//! one 16-byte descriptor per record at the record's index, and the same runs copy it, so a
//! gathered record and the descriptor its skinned vertex stage reads share one compacted index.
//! Records of rigid batches leave their descriptors unwritten; nothing reads them.
//!
//! The view buffers, the mirror and the run lists count as instance bytes in the scene's memory
//! census, like the batch buffers they gather from.
use std::sync::Arc;

use wgpu::Buffer;
use worldrunner_render_gpu::census::MemoryCensus;
use worldrunner_render_gpu::census::ResourceClass;
use worldrunner_render_gpu::census::Tracked;
use worldrunner_render_gpu::submission::Publications;
use worldrunner_render_post::PrepareContext;

use super::FrameUniform;
use super::ObjectDraws;
use super::ObjectRecording;
use super::SceneGpu;
use super::selection_reuse::Key as SelectionKey;
use super::selection_reuse::ShadowCascade;
use super::selection_reuse::{self};
use super::visibility::SelectedRange;
use crate::geometry::INSTANCE_BYTES;
use crate::instances::Ascending;
use crate::instances::BatchKey;
use crate::instances::Stamp;
use crate::skinning::SKIN_INSTANCE_BYTES;

pub(super) mod cull;
mod gather;
mod mirror;
mod plan;
pub(super) use gather::Shared;
#[cfg(test)]
use plan::Plan;
use plan::Workspace;

const STRIDE: u64 = INSTANCE_BYTES as u64;
const SKIN_STRIDE: u64 = SKIN_INSTANCE_BYTES as u64;

/// One indexed-indirect argument record: `index_count`, `instance_count`, `first_index`,
/// `base_vertex` and `first_instance`, the five words an indirect draw reads.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct IndirectArgs {
    pub index_count: u32,
    pub instance_count: u32,
    pub first_index: u32,
    pub base_vertex: i32,
    pub first_instance: u32,
}

impl IndirectArgs {
    fn bytes(self) -> [u8; 20] {
        let mut bytes = [0u8; 20];
        let words = [
            self.index_count,
            self.instance_count,
            self.first_index,
            self.base_vertex.cast_unsigned(),
            self.first_instance,
        ];
        for (index, word) in words.into_iter().enumerate() {
            bytes[index * 4..index * 4 + 4].copy_from_slice(&word.to_le_bytes());
        }
        bytes
    }
}

fn append_slot_bounds(bytes: &mut Vec<u8>, boxes: &[[glam::Vec3; 2]]) {
    let mut minimum = boxes[0][0];
    let mut maximum = boxes[0][1];
    for bounds in &boxes[1..] {
        minimum = minimum.min(bounds[0]);
        maximum = maximum.max(bounds[1]);
    }
    for value in [minimum.extend(0.0), maximum.extend(0.0)] {
        for component in value.to_array() {
            bytes.extend_from_slice(&component.to_le_bytes());
        }
    }
}

/// Everything the gathered bytes depend on.

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Key {
    selection: SelectionKey,
    /// Instance buffer contents, which the selection key does not cover.
    content: u64,
    /// Whether the previous-transform records are gathered too.
    previous: bool,
    /// Whether the scene has skinned batches, whose skin descriptors are gathered too.
    skin: bool,
}

/// A view buffer; the committed and in-transaction states share it, and it stays counted until
/// the last of them drops.
type ViewBuffer = Arc<Tracked<Buffer>>;

#[derive(Clone, Debug)]
struct Buffers {
    current: ViewBuffer,
    previous: Option<ViewBuffer>,
    /// One skin descriptor per record, at the record's index.
    skin: Option<ViewBuffer>,
}

/// What a gather needs of its destination buffers.
#[derive(Clone, Copy)]
struct Needs {
    records: u32,
    previous: bool,
    skin: bool,
}

impl Buffers {
    fn holds(&self, needs: Needs) -> bool {
        let big_enough = |buffer: &Option<ViewBuffer>, bytes: u64| {
            buffer.as_ref().is_some_and(|buffer| buffer.size() >= bytes)
        };
        let bytes = u64::from(needs.records) * STRIDE;
        self.current.size() >= bytes
            && (!needs.previous || big_enough(&self.previous, bytes))
            && (!needs.skin || big_enough(&self.skin, u64::from(needs.records) * SKIN_STRIDE))
    }

    fn allocate(device: &wgpu::Device, census: &MemoryCensus, needs: Needs) -> Option<Self> {
        let capacity = (u64::from(needs.records) * STRIDE).checked_next_power_of_two()?;
        let limits = device.limits();
        if capacity > limits.max_buffer_size {
            return None;
        }
        assert!(
            capacity <= limits.max_storage_buffer_binding_size,
            "view instance buffer of {capacity} bytes exceeds the device's storage binding limit"
        );
        let create = |label, size| {
            Arc::new(
                census
                    .create_buffer(
                        device,
                        label,
                        ResourceClass::Instance,
                        &wgpu::BufferDescriptor {
                            label: Some(label),
                            size,
                            usage: wgpu::BufferUsages::VERTEX
                                | wgpu::BufferUsages::STORAGE
                                | wgpu::BufferUsages::COPY_DST
                                | wgpu::BufferUsages::COPY_SRC,
                            mapped_at_creation: false,
                        },
                    )
                    .expect("view instance buffer fits the device memory"),
            )
        };
        Some(Self {
            current: create("view instances", capacity),
            previous: needs
                .previous
                .then(|| create("view previous instances", capacity)),
            skin: needs.skin.then(|| {
                let slots = capacity / STRIDE;
                create(
                    "view skin instances",
                    (slots * SKIN_STRIDE).max(wgpu::COPY_BUFFER_ALIGNMENT),
                )
            }),
        })
    }
}

/// The gathered groups of one view and the key they were gathered for.
#[derive(Clone, Debug, Default)]
pub(super) struct Resident {
    key: Option<Key>,
    buffers: Option<Buffers>,
    /// Ranges of the view buffer, one per (batch, LOD) in batch and LOD order.
    pub groups: Arc<[SelectedRange]>,
    /// The indirect argument records and buffer are owned by this resident, so a cancelled
    /// prepare cannot overwrite arguments still used by the committed resident.
    pub indirect: Option<IndirectResident>,
}

#[derive(Clone, Debug)]
pub(super) struct IndirectResident {
    buffer: Arc<Tracked<Buffer>>,
    records: Arc<[(SelectedRange, std::ops::Range<u32>, IndirectArgs)]>,
    bounds: Arc<Tracked<Buffer>>,
    cull_groups: Option<Arc<Tracked<Buffer>>>,
    culled: Option<Arc<Tracked<Buffer>>>,
}

type CullBuffers = (Arc<Tracked<Buffer>>, Arc<Tracked<Buffer>>);

impl Resident {
    pub(crate) fn gathered_bounds(&self) -> Option<&Buffer> {
        self.indirect.as_ref().map(|indirect| &**indirect.bounds)
    }
}

#[derive(Debug)]
struct Prepared {
    owner: Publications,
    resident: Resident,
}

/// Committed and in-transaction compaction of one view, like terrain streaming's residents.
#[derive(Debug, Default)]
pub(super) struct Compaction {
    pub committed: Arc<parking_lot::RwLock<Resident>>,
    drawing: parking_lot::RwLock<Option<Prepared>>,
    scratch: parking_lot::RwLock<gather::Scratch>,
    /// The plan and run lists of the view's last gather, built again by each one.
    workspace: parking_lot::RwLock<Workspace>,
    #[cfg(test)]
    pub observed: Observed,
}

impl Compaction {
    /// What a draw or preparation in `transaction` finds: that transaction's own preparation,
    /// otherwise the committed state.
    fn state_in(&self, transaction: Option<&Publications>) -> Resident {
        self.drawing
            .read()
            .as_ref()
            .filter(|prepared| transaction.is_some_and(|t| t.same_transaction(&prepared.owner)))
            .map_or_else(
                || self.committed.read().clone(),
                |prepared| prepared.resident.clone(),
            )
    }

    fn usable(&self, key: Key) -> Option<Resident> {
        #[cfg(test)]
        if self.observed.ranged_only.load() {
            return None;
        }
        let resident = self.state_in(Publications::current().as_ref());
        (resident.key == Some(key)).then_some(resident)
    }
}

/// The view whose selection is recorded: its shadow cascade, if any, and the frame's uniform.
#[derive(Clone, Copy)]
pub(super) struct SelectionView<'a> {
    /// The shadow cascade's index and matrix; `None` for the camera.
    pub cascade: Option<ShadowCascade>,
    pub frame: &'a FrameUniform,
}

impl SceneGpu {
    fn compaction_key(&self, cascade: Option<ShadowCascade>, frame: &FrameUniform) -> Key {
        self.compaction_key_at(self.instances.stamp(), cascade, frame)
    }

    /// `compaction_key` for a caller that already read the placements' `stamp`.
    fn compaction_key_at(
        &self,
        stamp: Stamp,
        cascade: Option<ShadowCascade>,
        frame: &FrameUniform,
    ) -> Key {
        Key {
            selection: self.selection_key_at(stamp.edits, cascade, frame),
            content: stamp.content,
            previous: self.instances.track_previous,
            skin: stamp.skinned,
        }
    }

    /// Selects together every view in `views` whose gathered instances `context`'s transaction
    /// must restage, so `prepare_view_compaction` then finds each selection built.
    pub(crate) fn select_stale_views(
        &self,
        context: &PrepareContext<'_>,
        views: &[Option<ShadowCascade>],
        frame: &FrameUniform,
    ) {
        let owner = context.publications();
        let stamp = self.instances.stamp();
        let stale: Vec<_> = views
            .iter()
            .copied()
            .filter(|&cascade| {
                let compaction = &self.views[selection_reuse::view_index(cascade)].compaction;
                compaction.state_in(Some(&owner)).key
                    != Some(self.compaction_key_at(stamp, cascade, frame))
            })
            .collect();
        self.select_views(&stale, frame);
    }

    /// Gathers a view's selected instances for the draws of the transaction that `context`
    /// belongs to. Call after the instance uploads and the frame are staged in `context`.
    /// Nothing is staged while the view's compaction key is unchanged.
    pub(crate) fn prepare_view_compaction(
        &self,
        context: &mut PrepareContext<'_>,
        cascade: Option<ShadowCascade>,
        frame: &FrameUniform,
    ) {
        let key = self.compaction_key(cascade, frame);
        let compaction = &self.views[selection_reuse::view_index(cascade)].compaction;
        let owner = context.publications();
        let latest = compaction.state_in(Some(&owner));
        if latest.key == Some(key) {
            return;
        }
        let selection = self.select_objects(cascade, frame);
        let mut work = compaction.workspace.write();
        if !work.arrange(&selection.ranges) || !self.gather_sources(work.keys(), key.previous) {
            return;
        }
        // A rigid scene that gains a skinned batch changes the key, so the mirror and the view
        // buffers gain their skin halves before a skinned record is gathered.
        let needs = Needs {
            records: work.plan().total,
            previous: key.previous,
            skin: key.skin,
        };
        let buffers = if needs.records == 0 {
            latest.buffers.clone()
        } else if let Some(buffers) =
            Self::gather_buffers(context.device(), &self.instances.census, &latest, needs)
        {
            self.stage_gather(context, compaction, &mut work, &buffers, needs, key.content);
            #[cfg(test)]
            compaction
                .observed
                .staged
                .store(compaction.observed.staged.load() + work.plan().copies.len());
            Some(buffers)
        } else {
            return;
        };
        let groups: Arc<[SelectedRange]> = work.plan().groups.as_slice().into();
        let indirect = self.stage_indirect(
            context,
            &groups,
            &work.plan().copies,
            buffers.as_ref(),
            cascade.is_some(),
        );
        let resident = Resident {
            key: Some(key),
            buffers,
            groups,
            indirect,
        };
        *compaction.drawing.write() = Some(Prepared {
            owner,
            resident: resident.clone(),
        });
        let committed = compaction.committed.clone();
        crate::compositor::publication::stage(context, &committed.clone(), move || {
            *committed.write() = resident;
        });
    }

    pub(crate) fn dispatch_view_cull(
        &self,
        context: &mut PrepareContext<'_>,
        cascade: ShadowCascade,
    ) {
        if !self.indirect_draws.load() {
            return;
        }
        #[cfg(test)]
        if !cull::enabled() {
            return;
        }
        let compaction = &self.views[selection_reuse::view_index(Some(cascade))].compaction;
        let resident = compaction.state_in(Some(&context.publications()));
        let Some(buffers) = resident.buffers else {
            return;
        };
        let Some(indirect) = resident.indirect else {
            return;
        };
        let Some(groups) = indirect.cull_groups.as_ref() else {
            return;
        };
        let Some(output) = indirect.culled.as_ref() else {
            return;
        };
        for index in 0..indirect.records.len() {
            context.upload_buffer(
                &indirect.buffer,
                u64::try_from(index).unwrap() * 20 + 4,
                &[0; 4],
            );
        }
        let instance_count = indirect
            .records
            .iter()
            .map(|(group, _, _)| group.slots.end - group.slots.start)
            .sum();
        cull::dispatch(
            context,
            &cull::CullingBuffers {
                instances: &buffers.current,
                bounds: &indirect.bounds,
                groups,
                arguments: &indirect.buffer,
                output,
                matrix: cascade.matrix,
                instance_count,
                group_count: u32::try_from(indirect.records.len())
                    .expect("indirect records fit u32"),
            },
        );
        #[cfg(test)]
        compaction
            .observed
            .cull_matrix
            .store(Some(cascade.matrix.to_cols_array().map(f32::to_bits)));
        #[cfg(test)]
        compaction
            .observed
            .cull_dispatches
            .store(compaction.observed.cull_dispatches.load() + 1);
    }

    /// Builds argument records and a buffer owned by the staged resident. A cancelled gather
    /// therefore cannot overwrite records that an in-flight draw still reads.
    fn stage_indirect(
        &self,
        context: &mut PrepareContext<'_>,
        groups: &[SelectedRange],
        copies: &[plan::Gather],
        buffers: Option<&Buffers>,
        cascade: bool,
    ) -> Option<IndirectResident> {
        if !self.indirect_draws.load() || groups.is_empty() {
            return None;
        }
        let records: Vec<_> = groups
            .iter()
            .flat_map(|group| {
                self.indirect_args(group)
                    .into_iter()
                    .map(|(indices, args)| (group.clone(), indices, args))
            })
            .collect();
        if records.is_empty() {
            return None;
        }
        let capacity = (u64::try_from(records.len()).ok()? * 20)
            .checked_next_power_of_two()?
            .max(20);
        if capacity > context.device().limits().max_buffer_size {
            return None;
        }
        let buffer = Arc::new(
            self.instances
                .census
                .create_buffer(
                    context.device(),
                    "view indirect arguments",
                    ResourceClass::Instance,
                    &wgpu::BufferDescriptor {
                        label: Some("view indirect arguments"),
                        size: capacity,
                        usage: wgpu::BufferUsages::INDIRECT
                            | wgpu::BufferUsages::STORAGE
                            | wgpu::BufferUsages::COPY_DST
                            | wgpu::BufferUsages::COPY_SRC,
                        mapped_at_creation: false,
                    },
                )
                .ok()?,
        );
        let mut bytes = Vec::with_capacity(records.len() * 20);
        for (_, _, args) in &records {
            bytes.extend_from_slice(&(*args).bytes());
        }
        context.upload_buffer(&buffer, 0, &bytes);
        let bounds = self.stage_gathered_bounds(context, copies)?;
        let cull_buffers = if cascade {
            Some(self.stage_cull_buffers(context, buffers?.current.as_ref(), &records)?)
        } else {
            None
        };
        let (cull_groups, culled) = cull_buffers.unzip();
        Some(IndirectResident {
            buffer,
            records: Arc::from(records),
            bounds,
            cull_groups,
            culled,
        })
    }

    fn stage_cull_buffers(
        &self,
        context: &mut PrepareContext<'_>,
        source: &Buffer,
        records: &[(SelectedRange, std::ops::Range<u32>, IndirectArgs)],
    ) -> Option<CullBuffers> {
        let table_size = u64::try_from(records.len()).ok()?.checked_mul(16)?;
        let limits = context.device().limits();
        if table_size > limits.max_buffer_size
            || table_size > limits.max_storage_buffer_binding_size
            || source.size() > limits.max_storage_buffer_binding_size
        {
            return None;
        }
        let table = self
            .instances
            .census
            .create_buffer(
                context.device(),
                "cascade culling group table",
                ResourceClass::Instance,
                &wgpu::BufferDescriptor {
                    label: Some("cascade culling group table"),
                    size: table_size,
                    usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST,
                    mapped_at_creation: false,
                },
            )
            .ok()?;
        Self::upload_cull_groups(context, &table, records);
        let output = self
            .instances
            .census
            .create_buffer(
                context.device(),
                "cascade culled instances",
                ResourceClass::Instance,
                &wgpu::BufferDescriptor {
                    label: Some("cascade culled instances"),
                    size: source.size(),
                    usage: wgpu::BufferUsages::STORAGE
                        | wgpu::BufferUsages::VERTEX
                        | wgpu::BufferUsages::COPY_SRC,
                    mapped_at_creation: false,
                },
            )
            .ok()?;
        Some((Arc::new(table), Arc::new(output)))
    }

    fn upload_cull_groups(
        context: &mut PrepareContext<'_>,
        table: &Buffer,
        records: &[(SelectedRange, std::ops::Range<u32>, IndirectArgs)],
    ) {
        let mut bytes = Vec::with_capacity(records.len() * 16);
        let mut previous = None;
        let mut owner = 0_u32;
        for (index, (group, _, args)) in records.iter().enumerate() {
            let key = (group.key, group.lod, group.slots.clone());
            if previous.as_ref() != Some(&key) {
                owner = u32::try_from(index).expect("indirect record index fits u32");
                previous = Some(key);
            }
            for word in [
                group.slots.start,
                group.slots.end - group.slots.start,
                args.first_instance,
                owner,
            ] {
                bytes.extend_from_slice(&word.to_le_bytes());
            }
        }
        context.upload_buffer(table, 0, &bytes);
    }

    fn stage_gathered_bounds(
        &self,
        context: &mut PrepareContext<'_>,
        copies: &[plan::Gather],
    ) -> Option<Arc<Tracked<Buffer>>> {
        let records: usize = copies
            .iter()
            .map(|copy| (copy.source.end - copy.source.start) as usize)
            .sum();
        if records == 0 {
            return None;
        }
        let bytes_len = records.checked_mul(32)?;
        let capacity = u64::try_from(bytes_len).ok()?.checked_next_power_of_two()?;
        let limits = context.device().limits();
        if capacity > limits.max_buffer_size {
            return None;
        }
        assert!(
            capacity <= limits.max_storage_buffer_binding_size,
            "gathered bounds buffer of {capacity} bytes exceeds the storage binding limit"
        );
        let buffer = Arc::new(
            self.instances
                .census
                .create_buffer(
                    context.device(),
                    "view gathered instance bounds",
                    ResourceClass::Instance,
                    &wgpu::BufferDescriptor {
                        label: Some("view gathered instance bounds"),
                        size: capacity,
                        usage: wgpu::BufferUsages::STORAGE
                            | wgpu::BufferUsages::COPY_DST
                            | wgpu::BufferUsages::COPY_SRC,
                        mapped_at_creation: false,
                    },
                )
                .ok()?,
        );
        let mut bytes = Vec::with_capacity(bytes_len);
        for copy in copies {
            let batch = &self.instances.batches[&copy.key];
            let bounds = batch.bounds.read();
            for slot in copy.source.clone() {
                append_slot_bounds(&mut bytes, bounds.boxes(slot as usize));
            }
        }
        context.upload_buffer(&buffer, 0, &bytes);
        Some(buffer)
    }

    /// The indirect argument records for every direct material draw in `group`.
    fn indirect_args(&self, group: &SelectedRange) -> Vec<(std::ops::Range<u32>, IndirectArgs)> {
        let (_, mesh, _) = group.key;
        let lod = &self.meshes[mesh].lods[group.lod];
        if group.slots.is_empty() {
            return Vec::new();
        }
        let mut records = Vec::new();
        self.append_lod_args(
            &mut records,
            mesh,
            group,
            group.lod,
            lod.vertices.base_vertex(),
        );
        if let Some(vertices) = &lod.transition {
            self.append_lod_args(
                &mut records,
                mesh,
                group,
                group.lod - 1,
                vertices.base_vertex(),
            );
        }
        records
    }

    fn append_lod_args(
        &self,
        records: &mut Vec<(std::ops::Range<u32>, IndirectArgs)>,
        mesh: usize,
        group: &SelectedRange,
        level: usize,
        base_vertex: i32,
    ) {
        let lod = &self.meshes[mesh].lods[level];
        let first = lod.indices.first();
        let mut push = |indices: std::ops::Range<u32>| {
            records.push((
                indices.clone(),
                IndirectArgs {
                    index_count: indices.end - indices.start,
                    instance_count: group.slots.end - group.slots.start,
                    first_index: indices.start,
                    base_vertex,
                    first_instance: group.slots.start,
                },
            ));
        };
        if let Some(slots) = &self.mesh_selection[mesh].material_slots[level] {
            for slot in slots {
                push(super::lod_material::slot_indices(first, slot));
            }
        } else {
            push(first..first + lod.index_count);
        }
    }
    /// Whether every batch of `keys`, which are the selected batches in key order, has a flushed
    /// buffer (and a previous buffer when `previous`, and a skinned batch a flushed skin
    /// stream). A scene whose batches are all flushed answers without asking any of them; a
    /// selection is built from the scene's batches, which are never removed, so each key names
    /// one.
    fn gather_sources(&self, keys: &[BatchKey], previous: bool) -> bool {
        if self.instances.all_flushed(previous) {
            return true;
        }
        let mut batches = Ascending::new(&self.instances.batches, keys.len());
        keys.iter().all(|key| {
            #[cfg(test)]
            self.gather
                .source_checks
                .store(self.gather.source_checks.load() + 1);
            batches
                .get(key)
                .is_some_and(|batch| batch.is_flushed(previous))
        })
    }

    /// Reuses the latest buffers while they hold what `needs` asks, otherwise allocates new
    /// ones; a grown buffer is never an in-place copy target.
    fn gather_buffers(
        device: &wgpu::Device,
        census: &MemoryCensus,
        latest: &Resident,
        needs: Needs,
    ) -> Option<Buffers> {
        match latest.buffers.as_ref().filter(|b| b.holds(needs)) {
            Some(existing) => Some(existing.clone()),
            None => Buffers::allocate(device, census, needs),
        }
    }

    /// Brings the mirror up to date for the plan's batches, then stages the view's dispatch.
    fn stage_gather(
        &self,
        context: &mut PrepareContext<'_>,
        compaction: &Compaction,
        work: &mut Workspace,
        buffers: &Buffers,
        needs: Needs,
        generation: u64,
    ) {
        let halves = mirror::Halves {
            previous: needs.previous,
            skin: needs.skin,
        };
        let mirror =
            self.gather
                .mirror
                .prepare(context, &self.instances, work.keys(), halves, generation);
        let mut bases = mirror.layout.bases(work.keys().len());
        let runs = work.runs(|key| bases.base(key));
        let bindings = gather::Bindings {
            mirror: mirror.buffers.as_ref().expect("allocated gather mirror"),
            current: &buffers.current,
            previous: buffers
                .previous
                .as_deref()
                .map(|b| &**b)
                .filter(|_| needs.previous),
            skin: buffers.skin.as_deref().map(|b| &**b).filter(|_| needs.skin),
        };
        self.gather.dispatch(
            context,
            &compaction.scratch,
            &self.instances.census,
            runs,
            &bindings,
        );
    }

    /// Records a view's selection: one draw per (batch, LOD) group from the view buffer when
    /// it holds exactly this selection, otherwise one draw per selected range. Returns the
    /// draws recorded and which of the two ways recorded them.
    pub(super) fn record_selection<const FILTER_ALPHA: bool>(
        &self,
        sink: &mut impl super::lod_material::DrawSink,
        view: SelectionView<'_>,
        ranges: &[SelectedRange],
    ) -> ObjectDraws {
        let SelectionView { cascade, frame } = view;
        let key = self.compaction_key(cascade, frame);
        let compaction = &self.views[selection_reuse::view_index(cascade)].compaction;
        let Some(resident) = compaction.usable(key) else {
            let mut drawn = ObjectDraws::new(ObjectRecording::Ranged);
            for range in ranges {
                self.record_lod_range::<FILTER_ALPHA>(sink, range, &mut drawn);
            }
            return drawn;
        };
        #[cfg(test)]
        compaction
            .observed
            .compacted_draws
            .store(compaction.observed.compacted_draws.load() + 1);
        let mut drawn = ObjectDraws::new(ObjectRecording::Compacted);
        let Some(buffers) = resident
            .buffers
            .as_ref()
            .filter(|_| !resident.groups.is_empty())
        else {
            return drawn;
        };
        let culled = cascade
            .and(resident.indirect.as_ref())
            .and_then(|indirect| indirect.culled.as_deref());
        #[cfg(test)]
        let culled = culled.filter(|_| cull::enabled());
        sink.instances(
            culled.unwrap_or(&buffers.current),
            buffers.previous.as_deref().map(|buffer| &**buffer),
            buffers.skin.as_deref().map(|buffer| &**buffer),
        );
        let _gathered_bounds = resident.gathered_bounds();
        if let Some(indirect) = resident.indirect.as_ref() {
            sink.indirect(&indirect.buffer, &indirect.records);
        }
        for group in resident.groups.iter() {
            self.record_lod_draws::<FILTER_ALPHA>(sink, group, &mut drawn);
        }
        drawn
    }
}

#[cfg(test)]
mod test_hooks;
#[cfg(test)]
pub(super) use test_hooks::Observed;
#[cfg(test)]
pub(crate) use test_hooks::{CommittedGather, CompactionBytes};
#[cfg(test)]
mod tests;

#[cfg(test)]
impl SceneGpu {
    /// Whether the scene draws compacted groups from indirect arguments, set by tests.
    pub(crate) fn set_indirect_draws_for_test(&self, supported: bool) {
        self.indirect_draws.store(supported);
    }

    pub(crate) fn set_cascade_culling_for_test(enabled: bool) {
        cull::set_enabled(enabled);
    }

    pub(crate) fn cascade_cull_dispatches_for_test(&self, view: usize) -> usize {
        self.views[view].compaction.observed.cull_dispatches.load()
    }

    pub(crate) fn cascade_cull_matrix_for_test(&self, view: usize) -> Option<glam::Mat4> {
        self.views[view]
            .compaction
            .observed
            .cull_matrix
            .load()
            .map(|bits| glam::Mat4::from_cols_array(&bits.map(f32::from_bits)))
    }

    pub(crate) fn indirect_cull_ranges_for_test(&self, view: usize) -> Vec<(u32, u32)> {
        self.views[view]
            .compaction
            .committed
            .read()
            .indirect
            .as_ref()
            .map_or(&[][..], |indirect| indirect.records.as_ref())
            .iter()
            .map(|(group, _, _)| (group.slots.start, group.slots.end - group.slots.start))
            .collect()
    }

    pub(crate) fn indirect_args_buffer_for_test(&self, view: usize) -> Option<(Buffer, usize)> {
        self.views[view]
            .compaction
            .committed
            .read()
            .indirect
            .as_ref()
            .map(|indirect| (Buffer::clone(&indirect.buffer), indirect.records.len()))
    }

    /// The committed indirect argument records of `view`, paired with the group and indices.
    pub(super) fn indirect_records_for_test(
        &self,
        view: usize,
    ) -> Vec<(
        (crate::instances::BatchKey, usize),
        std::ops::Range<u32>,
        IndirectArgs,
    )> {
        let resident = self.views[view].compaction.committed.read().clone();
        resident
            .indirect
            .as_ref()
            .map_or(&[][..], |indirect| indirect.records.as_ref())
            .iter()
            .map(|(group, indices, args)| ((group.key, group.lod), indices.clone(), *args))
            .collect()
    }

    /// The `(batch, LOD)` groups of the view's last published selection, in view order.
    pub(crate) fn published_groups_for_test(
        &self,
        view: usize,
    ) -> Option<Vec<(crate::instances::BatchKey, usize)>> {
        let selection = self.views[view].published.read();
        let plan = Plan::new(&selection.ranges)?;
        Some(
            plan.groups
                .iter()
                .map(|group| (group.key, group.lod))
                .collect(),
        )
    }

    /// The instance counts of the view's last published selection groups, in view order.
    pub(crate) fn published_group_counts_for_test(&self, view: usize) -> Option<Vec<u32>> {
        let selection = self.views[view].published.read();
        let plan = Plan::new(&selection.ranges)?;
        Some(
            plan.groups
                .iter()
                .map(|group| group.slots.end - group.slots.start)
                .collect(),
        )
    }
}
