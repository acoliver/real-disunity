//! The two ways to plan a frame: building it, which counts what it writes and names the record
//! that refused it, and checking it, which counts nothing.

use std::collections::BTreeSet;

use worldrunner_render_post::contracts::AllocationKey;

use crate::error::ProgramError;
use crate::ids::TextureId;
use crate::offscreen::OperationList;
use crate::stats::Counters;

use super::build_metrics::BuildSpan;
use super::list_replay::{ListBuild, ListMode};
use super::retained_recipes::Fresh;
use super::{
    AssemblyStorage, AuthoredProducer, BuildMetrics, ConstantsPlan, DefaultBuffers, DrawCounts,
    Finish, OffscreenError, OffscreenFrame, OffscreenOperations, OffscreenState, PlannedRecords,
    ProgramArena, ProgramRuntime, Refusal, Tracker, constants_use, dots, make_producer_plan,
    producer, steps,
};

struct PlannedAssembly<'a> {
    storage: AssemblyStorage<'a>,
    records: PlannedRecords,
    draws: usize,
    recipes: RecipeCounts,
}

/// How many of a build's records and camera passes replayed a retained recipe and how many were
/// planned from their inputs.
#[derive(Clone, Copy)]
struct RecipeCounts {
    records: usize,
    /// Records whose recipe was replayed. A record inside a replayed list is counted by the list.
    replayed: usize,
    rebuilt: usize,
    passes: usize,
    passes_rebuilt: usize,
}

impl RecipeCounts {
    fn of(storage: &AssemblyStorage<'_>, records: usize) -> Self {
        let (replayed, _) = storage.fresh.replayed_counts();
        let (lists, _) = storage.lists.replayed_counts();
        let passes = storage.counts.cameras.len();
        Self {
            records,
            replayed,
            rebuilt: records.saturating_sub(replayed + lists),
            passes,
            passes_rebuilt: passes.saturating_sub(replayed),
        }
    }

    fn count(self, counters: &Counters) {
        counters.recipes_counted(self.replayed, self.rebuilt, self.passes_rebuilt);
    }
}

/// A frame's operations and the render textures they write. A build yields `None` instead when a replayed list binds a
/// constants buffer this build did not fill, so the frame is to be built again with every list
/// planned.
struct Assembled {
    operations: OffscreenOperations,
    written: Vec<TextureId>,
}

/// The operations of a build, how many of them are the constants uploads that come first, and the
/// constants buffers those uploads fill.
struct Finished {
    operations: OperationList,
    uploads: usize,
    constants: Vec<AllocationKey>,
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
        let (operations, written) = self.assemble(runtime, arena, frame, (None, true), metrics)?;
        self.textures.mark_written(written);
        Ok(operations)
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
        let (mut operations, written) =
            self.assemble(runtime, arena, frame, (selected.clone(), false), None)?;
        operations.freeze_terminal(screen)?;
        self.textures.mark_written(written);
        Ok((operations, selected.map(|(_, observation)| observation)))
    }

    /// Plans one frame as [`build`](Self::build) does and gives the operations up. The render
    /// textures the frame would write do not count as written, because nothing of this frame is
    /// run: a host builds the parts of a refused frame this way to find the one at fault, and the
    /// frame it then runs is the one that counts.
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
        self.assemble(runtime, arena, frame, (None, false), metrics)
            .map(|_operations| ())
            .map_err(|refusal| refusal.error)
    }

    /// Plans one frame into its operations and the render textures they write, and keeps nothing of
    /// what the frame writes: [`build`](Self::build) counts the writes once the frame is built, and
    /// [`check`](Self::check) never does. Only a plain build (`reuse`) replays and keeps recipes
    /// and lists; a check, a terminal capture, a selected producer or a frame with taps plans every
    /// record.
    fn assemble(
        &mut self,
        runtime: &mut ProgramRuntime,
        arena: &ProgramArena,
        frame: &OffscreenFrame,
        (selected, reuse): (
            Option<(AuthoredProducer, producer::ProducerObservation)>,
            bool,
        ),
        metrics: Option<&BuildMetrics>,
    ) -> Result<(OffscreenOperations, Vec<TextureId>), Refusal> {
        let reuse = reuse && selected.is_none() && frame.taps.is_empty();
        let mode = if reuse {
            ListMode::Replay
        } else {
            ListMode::Off
        };
        let first =
            self.assemble_once(runtime, arena, frame, (selected, reuse), (mode, metrics))?;
        if let Some(done) = first {
            return Ok((done.operations, done.written));
        }
        // Only the constants buffers' growth reaches here: the lists are planned again against the
        // buffers the first attempt made, and kept for the next build.
        let again = (None, reuse);
        match self.assemble_once(runtime, arena, frame, again, (ListMode::Capture, metrics))? {
            Some(done) => Ok((done.operations, done.written)),
            None => Err(OffscreenError::Refused(
                "a build that replays no list found one stale".into(),
            )
            .into()),
        }
    }

    fn assemble_once(
        &mut self,
        runtime: &mut ProgramRuntime,
        arena: &ProgramArena,
        frame: &OffscreenFrame,
        (selected, reuse): (
            Option<(AuthoredProducer, producer::ProducerObservation)>,
            bool,
        ),
        (mode, metrics): (ListMode, Option<&BuildMetrics>),
    ) -> Result<Option<Assembled>, Refusal> {
        let targets = BuildSpan::start(metrics.map(|metrics| &metrics.targets));
        let defaults = self.prepare_targets(runtime, arena, frame)?;
        drop(targets);
        let plan = BuildSpan::start(metrics.map(|metrics| &metrics.plan));
        let planned = self.plan_assembly(
            runtime,
            arena,
            frame,
            defaults,
            (selected.as_ref(), (reuse, mode)),
            metrics,
        );
        drop(plan);
        let finished = planned
            .and_then(|planned| self.finish_assembly(runtime, arena, frame, selected, planned));
        self.frame_draws.clear();
        finished
    }

    fn plan_assembly<'a>(
        &mut self,
        runtime: &mut ProgramRuntime,
        arena: &ProgramArena,
        frame: &OffscreenFrame,
        defaults: DefaultBuffers,
        (selected, (reuse, mode)): (
            Option<&(AuthoredProducer, producer::ProducerObservation)>,
            (bool, ListMode),
        ),
        metrics: Option<&'a BuildMetrics>,
    ) -> Result<PlannedAssembly<'a>, Refusal> {
        let alignment = runtime
            .device()
            .limits()
            .min_uniform_buffer_offset_alignment;
        let lease = arena.lease();
        self.lists.begin(&lease);
        let mut storage = AssemblyStorage {
            metrics,
            tracker: Tracker::reusing_keys(lease.clone(), self.finish_cache.begin(&lease)),
            constants: ConstantsPlan::new(alignment, self.constants_limits(runtime)),
            missing: BTreeSet::new(),
            counts: DrawCounts::default(),
            shares: Vec::new(),
            fresh: Fresh::new(reuse),
            lists: ListBuild::new(mode),
        };
        let records = self.plan_records(runtime, frame, defaults, selected, &mut storage)?;
        let draws = records.steps.iter().map(steps::Step::planned_draws).sum();
        let recipes = RecipeCounts::of(&storage, frame.records.len());
        if let Some(metrics) = metrics {
            let (_, reused_draws) = storage.fresh.replayed_counts();
            let (_, list_draws) = storage.lists.replayed_counts();
            add(&metrics.camera_passes, recipes.passes);
            add(&metrics.planned_draws, draws);
            add(&metrics.records_reused, recipes.records - recipes.rebuilt);
            add(&metrics.records_rebuilt, recipes.rebuilt);
            add(&metrics.camera_passes_rebuilt, recipes.passes_rebuilt);
            add(&metrics.draws_rebuilt, draws - reused_draws - list_draws);
        }
        Ok(PlannedAssembly {
            storage,
            records,
            draws,
            recipes,
        })
    }

    fn finish_assembly(
        &mut self,
        runtime: &mut ProgramRuntime,
        arena: &ProgramArena,
        frame: &OffscreenFrame,
        selected: Option<(AuthoredProducer, producer::ProducerObservation)>,
        planned: PlannedAssembly<'_>,
    ) -> Result<Option<Assembled>, Refusal> {
        let mut storage = planned.storage;
        let records = planned.records;
        let recipes = planned.recipes;
        let Some(finished) = self.finish_steps(runtime, &mut storage, records.steps)? else {
            return Ok(None);
        };
        let Finished {
            operations,
            uploads: upload_count,
            constants,
        } = finished;
        let _finish_span = BuildSpan::start(storage.metrics.map(|metrics| &metrics.finish));
        let tracker = storage.tracker;
        let producer = make_producer_plan(
            selected,
            records.selected_range,
            upload_count,
            frame,
            &operations,
            &tracker,
        );
        runtime
            .counters
            .tracker_views_registered(tracker.registered_views());
        let written = tracker.written_textures();
        self.recipes.publish(storage.fresh, frame.records.len());
        storage.lists.count(&runtime.counters);
        recipes.count(&runtime.counters);
        self.lists.publish(
            storage.lists,
            (&operations, upload_count),
            (&constants, frame.records.len()),
        );
        #[cfg(feature = "test-support")]
        let original_roster = crate::offscreen::OriginalOperationRoster::freeze(
            operations.iter().map(|operation| operation.id),
        );
        let operations = OffscreenOperations {
            device: runtime.device().clone(),
            authority: runtime.authority().clone(),
            lease: arena.lease(),
            tracker,
            operations,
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
            #[cfg(feature = "test-support")]
            original_roster,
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
    ) -> Result<Option<Finished>, OffscreenError> {
        let metrics = storage.metrics;
        let upload_span = BuildSpan::start(metrics.map(|metrics| &metrics.upload));
        let uploads = self.upload_constants(
            runtime,
            &mut storage.tracker,
            &storage.constants,
            &mut storage.shares,
        )?;
        let mut operations = self.operation_storage.take();
        let capacity = operations.capacity();
        let upload_count = uploads.len();
        operations.reserve(upload_count + steps.len());
        if operations.capacity() != capacity {
            runtime.counters.offscreen_operation_list_grew();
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
            self.finish_cache
                .end(storage.tracker.registry.finish_imports());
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
            .end(storage.tracker.registry.finish_imports());
        finished?;
        Ok(Some(Finished {
            operations,
            uploads: upload_count,
            constants,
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
