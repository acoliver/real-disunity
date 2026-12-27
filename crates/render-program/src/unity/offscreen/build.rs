//! The two ways to plan a frame: building it, which counts what it writes and names the record
//! that refused it, and checking it, which records neither writes nor draw-list totals.

use std::collections::BTreeSet;
use std::time::Duration;

use worldrunner_render_post::contracts::AllocationKey;

use crate::error::ProgramError;
use crate::ids::TextureId;
use crate::offscreen::OperationList;

use super::build_metrics::BuildSpan;
use super::list_replay::{ListBuild, ListMode};
use super::{
    AssemblyStorage, AuthoredProducer, BuildMetrics, BuildOffer, ConstantsPlan, DefaultBuffers,
    DrawCounts, Finish, OffscreenError, OffscreenFrame, OffscreenOperations, OffscreenState,
    PlannedRecords, ProgramArena, ProgramRuntime, Refusal, Tracker, constants_use, dots,
    make_producer_plan, producer, steps,
};

struct PlannedAssembly<'a> {
    storage: AssemblyStorage<'a>,
    records: PlannedRecords,
    draws: usize,
}

pub(super) fn validate_record_slots(
    records: usize,
    record_offset: usize,
    kind: super::BuildKind,
    retain_selections: bool,
    record_slots: Option<super::RecordSlots<'_>>,
) -> Result<(), OffscreenError> {
    let Some(mapping) = record_slots else {
        record_offset
            .checked_add(records)
            .ok_or(OffscreenError::RecordSlotOverflow)?;
        return Ok(());
    };
    if kind != super::BuildKind::Sync || !retain_selections {
        return Err(OffscreenError::RecordSlotsWrongKind);
    }
    if mapping.ordinals.len() != records {
        return Err(OffscreenError::RecordSlotsLength {
            records,
            slots: mapping.ordinals.len(),
        });
    }
    record_offset
        .checked_add(mapping.original_len)
        .ok_or(OffscreenError::RecordSlotOverflow)?;
    let mut previous = None;
    for &ordinal in mapping.ordinals {
        if ordinal >= mapping.original_len || previous.is_some_and(|last| ordinal <= last) {
            return Err(OffscreenError::RecordSlotsInvalid);
        }
        previous = Some(ordinal);
    }
    Ok(())
}

/// A frame's operations and the render textures they write.
struct Assembled {
    operations: OffscreenOperations,
    written: Vec<TextureId>,
}

/// What a discarded attempt built that the state keeps: the programs stay in the state, so the
/// attempt that follows it finds them made and would otherwise report none.
#[derive(Clone, Copy, Default)]
struct Carried {
    programs: usize,
    time: Duration,
}

#[derive(Clone, Copy)]
struct Attempt<'a> {
    mode: ListMode,
    metrics: Option<&'a BuildMetrics>,
    offer: BuildOffer<'a>,
    finish_frame: bool,
}

impl Attempt<'_> {
    fn unretained(mode: ListMode, metrics: Option<&BuildMetrics>) -> Attempt<'_> {
        Attempt {
            mode,
            metrics,
            offer: BuildOffer::default(),
            finish_frame: true,
        }
    }
}

impl Carried {
    fn from_counts(counts: &DrawCounts) -> Self {
        Self {
            programs: counts.programs_built,
            time: counts.program_time,
        }
    }
}

/// The operations of a build, how many of them are the constants uploads that come first, and the
/// constants buffers those uploads fill.
struct Finished {
    operations: OperationList,
    uploads: usize,
    constants: Vec<AllocationKey>,
    mesh_writes: Vec<(AllocationKey, super::mesh_upload::PendingWrite)>,
}

#[cfg(feature = "test-support")]
impl Finished {
    fn original_roster(&self) -> Option<crate::offscreen::OriginalOperationRoster> {
        crate::offscreen::OriginalOperationRoster::freeze(
            self.operations.iter().map(|operation| operation.id),
        )
    }
}

impl OffscreenState {
    /// Resolves and packs one frame into the typed operations that run it, in call order.
    ///
    /// Nothing is recorded and nothing is submitted. Call it while no frame is being recorded,
    /// so a render texture that changed can release its old storage at once. The render textures
    /// the operations write count as written from here on, since the host runs a frame it builds.
    ///
    /// # Errors
    /// Fails by name on a record that names something the frame or the state lacks, a pass or
    /// variant the shader has none of, a vertex channel the mesh lacks, a copy that does not fit
    /// and a format this renderer does not draw into. Nothing of the frame is kept. The
    /// [`Refusal`] also says which record of the frame caused it when the state met the error
    /// while planning one.
    pub fn build(
        &mut self,
        runtime: &mut ProgramRuntime,
        arena: &ProgramArena,
        frame: &OffscreenFrame,
    ) -> Result<OffscreenOperations, Refusal> {
        self.build_measured(runtime, arena, frame, None)
    }

    /// Builds as [`build`](Self::build) does, accumulating optional CPU metrics.
    ///
    /// # Errors
    /// The errors of [`build`](Self::build).
    pub fn build_measured(
        &mut self,
        runtime: &mut ProgramRuntime,
        arena: &ProgramArena,
        frame: &OffscreenFrame,
        metrics: Option<&BuildMetrics>,
    ) -> Result<OffscreenOperations, Refusal> {
        let offer = BuildOffer {
            replay: metrics.map(|metrics| &metrics.replay),
            ..BuildOffer::default()
        };
        self.build_offer(runtime, arena, frame, offer, metrics)
    }

    /// Builds ordinary or synchronous work with an optional replay tally and optional CPU spans.
    /// # Errors
    /// The errors of [`build`](Self::build).
    pub fn build_offer(
        &mut self,
        runtime: &mut ProgramRuntime,
        arena: &ProgramArena,
        frame: &OffscreenFrame,
        offer: BuildOffer<'_>,
        metrics: Option<&BuildMetrics>,
    ) -> Result<OffscreenOperations, Refusal> {
        validate_record_slots(
            frame.records.len(),
            offer.record_offset,
            offer.kind,
            offer.retain_selections,
            offer.record_slots,
        )?;
        let attempt = Attempt {
            mode: ListMode::Replay,
            metrics,
            offer,
            finish_frame: !offer.retain_selections,
        };
        let (operations, written) = self.assemble(runtime, arena, frame, None, attempt)?;
        self.textures.mark_written(written);
        Ok(operations)
    }

    /// Discards retained synchronous selections beyond the global end of a completed drain.
    pub fn finish_sync_frame(&mut self, records: usize) {
        self.planning.finish_frame(records);
    }

    /// Builds a frame and freezes the native color screen's terminal writer path before appending
    /// its one staging readback.
    ///
    /// # Errors
    /// Fails like [`build`](Self::build), or when `screen` is not a copyable color texture with a
    /// verifiable packet-local clear/copy ancestry. A refused plan does not mark textures written.
    pub fn build_with_terminal(
        &mut self,
        runtime: &mut ProgramRuntime,
        arena: &ProgramArena,
        frame: &OffscreenFrame,
        screen: crate::ids::TextureId,
    ) -> Result<OffscreenOperations, Refusal> {
        self.build_terminal(runtime, arena, frame, screen, None)
            .map(|(operations, _)| operations)
    }

    /// Builds terminal work and records the selected original producer for later checked admission.
    ///
    /// # Errors
    /// Fails like [`build_with_terminal`](Self::build_with_terminal), without marking writes.
    pub fn build_with_terminal_producer(
        &mut self,
        runtime: &mut ProgramRuntime,
        arena: &ProgramArena,
        frame: &OffscreenFrame,
        screen: crate::ids::TextureId,
        selected: AuthoredProducer,
    ) -> Result<(OffscreenOperations, super::producer::ProducerObservation), Refusal> {
        let observation = super::producer::ProducerObservation::default();
        let result = self.build_terminal(
            runtime,
            arena,
            frame,
            screen,
            Some((selected, observation.clone())),
        )?;
        Ok((result.0, observation))
    }

    fn build_terminal(
        &mut self,
        runtime: &mut ProgramRuntime,
        arena: &ProgramArena,
        frame: &OffscreenFrame,
        screen: crate::ids::TextureId,
        selected: Option<(AuthoredProducer, super::producer::ProducerObservation)>,
    ) -> Result<
        (
            OffscreenOperations,
            Option<super::producer::ProducerObservation>,
        ),
        Refusal,
    > {
        if !frame.taps.is_empty() {
            return Err(OffscreenError::Refused(
                "terminal observation requires ordinary work without eager taps".into(),
            )
            .into());
        }
        let (mut operations, written) = self.assemble(
            runtime,
            arena,
            frame,
            selected.clone(),
            Attempt::unretained(ListMode::Off, None),
        )?;
        operations.freeze_terminal(screen)?;
        self.textures.mark_written(written);
        Ok((operations, selected.map(|(_, observation)| observation)))
    }

    /// Plans one frame as [`build`](Self::build) does and gives the operations up. The render
    /// textures the frame would write do not count as written, and runtime draw-list totals stay
    /// unchanged. A host checks parts of a refused frame this way to find the one at fault before
    /// building the frame it will run.
    ///
    /// # Errors
    /// The errors of [`build`](Self::build), without the record.
    pub fn check(
        &mut self,
        runtime: &mut ProgramRuntime,
        arena: &ProgramArena,
        frame: &OffscreenFrame,
    ) -> Result<(), OffscreenError> {
        self.check_measured(runtime, arena, frame, None)
    }

    /// Checks as [`check`](Self::check) does, accumulating optional CPU metrics.
    ///
    /// # Errors
    /// The errors of [`check`](Self::check).
    pub fn check_measured(
        &mut self,
        runtime: &mut ProgramRuntime,
        arena: &ProgramArena,
        frame: &OffscreenFrame,
        metrics: Option<&BuildMetrics>,
    ) -> Result<(), OffscreenError> {
        let retained = std::mem::take(&mut self.planning);
        let result = self.assemble(
            runtime,
            arena,
            frame,
            None,
            Attempt::unretained(ListMode::Check, metrics),
        );
        self.planning = retained;
        result
            .map(|_operations| ())
            .map_err(|refusal| refusal.error)
    }

    /// Plans one frame into its operations and the render textures they write, and keeps nothing of
    /// what the frame writes: [`build`](Self::build) counts the writes once the frame is built, and
    /// [`check`](Self::check) never does. Only a plain build replays and keeps lists; a
    /// check, a terminal capture, a selected producer or a frame with taps plans every record.
    fn assemble(
        &mut self,
        runtime: &mut ProgramRuntime,
        arena: &ProgramArena,
        frame: &OffscreenFrame,
        selected: Option<(AuthoredProducer, producer::ProducerObservation)>,
        mut attempt: Attempt<'_>,
    ) -> Result<(OffscreenOperations, Vec<TextureId>), Refusal> {
        if attempt.mode == ListMode::Replay && !frame.taps.is_empty() {
            attempt.mode = ListMode::Off;
        }
        // A stale attempt writes the programs and their time it kept into `carried`, so the retry
        // counts them once, in the final lists.
        let mut carried = Carried::default();
        let first = self.assemble_once(runtime, arena, frame, selected, (attempt, &mut carried))?;
        if let Some(done) = first {
            return Ok((done.operations, done.written));
        }
        // Only the constants buffers' growth reaches here: the lists are planned again against the
        // buffers the first attempt made, and kept for the next build.
        attempt.mode = ListMode::Capture;
        match self.assemble_once(runtime, arena, frame, None, (attempt, &mut carried))? {
            Some(done) => Ok((done.operations, done.written)),
            None => Err(OffscreenError::Refused(
                "a build that replays no list found one stale".into(),
            )
            .into()),
        }
    }

    /// Plans and finishes one attempt. `None` means the attempt found a stale replayed list:
    /// `carried` then holds the programs and their time the state keeps, and the caller builds the
    /// frame again with every list planned.
    fn assemble_once(
        &mut self,
        runtime: &mut ProgramRuntime,
        arena: &ProgramArena,
        frame: &OffscreenFrame,
        selected: Option<(AuthoredProducer, producer::ProducerObservation)>,
        (attempt, carried): (Attempt<'_>, &mut Carried),
    ) -> Result<Option<Assembled>, Refusal> {
        let metrics = attempt.metrics;
        let targets = BuildSpan::start(metrics.map(|metrics| &metrics.targets));
        let defaults = self.prepare_targets(runtime, arena, frame)?;
        drop(targets);
        let plan = BuildSpan::start(metrics.map(|metrics| &metrics.plan));
        let planned = self
            .plan_assembly(
                runtime,
                arena,
                frame,
                (defaults, selected.as_ref()),
                attempt,
            )
            .map(|mut planned| {
                planned.storage.counts.programs_built += carried.programs;
                planned.storage.counts.program_time += carried.time;
                planned
            });
        drop(plan);
        let finished = planned.and_then(|planned| {
            self.finish_assembly(
                runtime,
                arena,
                frame,
                selected,
                (planned, carried, attempt.offer),
            )
        });
        self.frame_draws.clear();
        finished
    }

    /// Imports each mesh buffer with an unsubmitted write as mutable, before any list reads it.
    fn import_pending_meshes(
        &mut self,
        runtime: &ProgramRuntime,
        storage: &mut AssemblyStorage<'_>,
    ) -> Result<(), OffscreenError> {
        for (buffer, write) in self.meshes.pending_writes() {
            let gpu_buffer = runtime.gpu_buffer(buffer)?;
            let key = storage.tracker.import_buffer(
                &gpu_buffer,
                worldrunner_render_post::contracts::ResourceLifetime::PersistentMutable,
                None,
            )?;
            storage
                .shares
                .push(runtime.store.buffer_reservation(buffer)?);
            storage.mesh_uploads.push((key, write));
        }
        Ok(())
    }

    fn plan_assembly<'a>(
        &mut self,
        runtime: &mut ProgramRuntime,
        arena: &ProgramArena,
        frame: &OffscreenFrame,
        (defaults, selected): (
            DefaultBuffers,
            Option<&(AuthoredProducer, producer::ProducerObservation)>,
        ),
        attempt: Attempt<'a>,
    ) -> Result<PlannedAssembly<'a>, Refusal> {
        let alignment = runtime
            .device()
            .limits()
            .min_uniform_buffer_offset_alignment;
        let lease = arena.lease();
        self.lists.begin(&lease);
        let metrics = attempt.metrics;
        let mut storage = AssemblyStorage {
            metrics,
            tracker: Tracker::reusing_keys(
                lease.clone(),
                self.finish_cache.begin(&lease, attempt.offer.kind),
            ),
            constants: ConstantsPlan::new(alignment, self.constants_limits(runtime)),
            missing: BTreeSet::new(),
            counts: DrawCounts::default(),
            shares: Vec::new(),
            mesh_uploads: Vec::new(),
            lists: ListBuild::for_frame(attempt.mode, attempt.offer, frame),
        };
        self.import_pending_meshes(runtime, &mut storage)?;
        let records = self.plan_records(
            runtime,
            frame,
            defaults,
            steps::RecordWindow {
                offset: attempt.offer.record_offset,
                slots: attempt.offer.record_slots,
                selected: selected.map(|(producer, _)| producer.record_index),
                finish_frame: attempt.finish_frame,
            },
            &mut storage,
        )?;
        let draws = records.steps.iter().map(steps::Step::planned_draws).sum();
        if let Some(metrics) = metrics {
            let (lists, list_draws) = storage.lists.replayed_counts();
            add(&metrics.camera_passes, storage.counts.cameras.len());
            add(&metrics.planned_draws, draws);
            add(&metrics.records_reused, lists);
            add(&metrics.records_planned, frame.records.len() - lists);
            add(&metrics.draws_planned, draws - list_draws);
        }
        Ok(PlannedAssembly {
            storage,
            records,
            draws,
        })
    }

    fn finish_assembly(
        &mut self,
        runtime: &mut ProgramRuntime,
        arena: &ProgramArena,
        frame: &OffscreenFrame,
        selected: Option<(AuthoredProducer, producer::ProducerObservation)>,
        (planned, carried, offer): (PlannedAssembly<'_>, &mut Carried, BuildOffer<'_>),
    ) -> Result<Option<Assembled>, Refusal> {
        let mut storage = planned.storage;
        let records = planned.records;
        let Some(finished) = self.finish_steps(runtime, &mut storage, records.steps, carried)?
        else {
            return Ok(None);
        };
        let _finish_span = BuildSpan::start(storage.metrics.map(|metrics| &metrics.finish));
        let tracker = storage.tracker;
        let producer = make_producer_plan(
            selected,
            records.selected_range,
            finished.uploads,
            frame,
            &finished.operations,
            &tracker,
        );
        runtime
            .counters
            .tracker_views_registered(tracker.registered_views());
        let written = tracker.written_textures();
        self.lists.publish(
            storage.lists,
            (offer, &runtime.counters),
            (&finished.operations, finished.uploads),
            (&finished.constants, frame.records.len()),
        );
        let operations = OffscreenOperations {
            device: runtime.device().clone(),
            authority: runtime.authority().clone(),
            lease: arena.lease(),
            tracker,
            #[cfg(feature = "test-support")]
            original_roster: finished.original_roster(),
            operations: finished.operations,
            mesh_writes: finished
                .mesh_writes
                .into_iter()
                .map(|(key, write)| (key, write.submitted))
                .collect(),
            reads: records.reads,
            exports: Vec::new(),
            shares: storage.shares,
            missing: storage.missing.into_iter().collect(),
            counts: storage.counts,
            constants_use: constants_use(&storage.constants),
            planned_draws: planned.draws,
            taps: records.taps,
            terminal: None,
            terminal_image: None,
            producer,
        };
        Ok(Some(Assembled {
            operations,
            written,
        }))
    }

    fn finish_steps(
        &mut self,
        runtime: &mut ProgramRuntime,
        storage: &mut AssemblyStorage<'_>,
        steps: Vec<steps::Step>,
        carried: &mut Carried,
    ) -> Result<Option<Finished>, OffscreenError> {
        let metrics = storage.metrics;
        let kind = storage.lists.kind();
        let upload_span = BuildSpan::start(metrics.map(|metrics| &metrics.upload));
        let uploads = self.upload_constants(
            runtime,
            &mut storage.tracker,
            &storage.constants,
            &mut storage.shares,
        )?;
        let mut operations = self.operation_storage.take();
        let capacity = operations.capacity();
        let mesh_writes = std::mem::take(&mut storage.mesh_uploads);
        let mesh_count = mesh_writes.len();
        let upload_count = mesh_count + uploads.len();
        operations.reserve(upload_count + steps.len());
        if operations.capacity() != capacity {
            runtime.counters.offscreen_operation_list_grew();
        }
        for (index, (key, write)) in mesh_writes.iter().enumerate() {
            operations.push(super::mesh_upload::operation(
                &storage.tracker,
                *key,
                &write.bytes,
                index,
            )?);
        }
        let constants_keys: Vec<AllocationKey> = uploads
            .into_iter()
            .map(|(key, upload)| {
                operations.push(upload);
                key
            })
            .collect();
        drop(upload_span);
        let stale = steps
            .iter()
            .any(|step| matches!(step, steps::Step::Replay(replayed) if replayed.is_stale(&constants_keys)));
        if stale {
            *carried = Carried::from_counts(&storage.counts);
            self.finish_cache
                .end(kind, storage.tracker.registry.finish_imports());
            return Ok(None);
        }
        let constants = constants_keys.clone();
        let _finish_span = BuildSpan::start(metrics.map(|metrics| &metrics.finish));
        let mut finish = Finish {
            metrics,
            runtime,
            tracker: &mut storage.tracker,
            pipelines: &mut self.pipelines,
            fingerprints: &mut self.pipeline_fingerprints,
            cache: &mut self.finish_cache,
            constants: constants_keys,
        };
        let finished = finish.operations(steps, &self.frame_draws, &mut operations);
        self.finish_cache
            .end(kind, storage.tracker.registry.finish_imports());
        finished?;
        Ok(Some(Finished {
            operations,
            uploads: upload_count,
            constants,
            mesh_writes,
        }))
    }

    fn prepare_targets(
        &mut self,
        runtime: &mut ProgramRuntime,
        arena: &ProgramArena,
        frame: &OffscreenFrame,
    ) -> Result<DefaultBuffers, Refusal> {
        if !arena.belongs_to(runtime) {
            return Err(OffscreenError::from(ProgramError::ForeignArena).into());
        }
        self.textures.sync(runtime, &frame.render_textures)?;
        let mut defaults = match self.defaults {
            Some(defaults) => defaults,
            None => DefaultBuffers::create(runtime)?,
        };
        if dots::frame_has_batch(frame) {
            defaults.provide_indirect(runtime)?;
        }
        self.defaults = Some(defaults);
        Ok(defaults)
    }
}

/// Adds `count` to an additive build counter.
fn add(counter: &std::cell::Cell<usize>, count: usize) {
    counter.set(counter.get() + count);
}
