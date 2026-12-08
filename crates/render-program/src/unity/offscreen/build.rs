//! The two ways to plan a frame: building it, which counts what it writes and names the record
//! that refused it, and checking it, which counts nothing.

use std::collections::BTreeSet;

use worldrunner_render_post::contracts::TypedOperation;

use crate::error::ProgramError;
use crate::ids::TextureId;
use crate::runtime::PhaseSpan;

use super::{
    AssemblyStorage, AuthoredProducer, ConstantsPlan, DefaultBuffers, DrawCounts, Finish,
    OffscreenError, OffscreenFrame, OffscreenOperations, OffscreenState, PlannedRecords,
    ProgramArena, ProgramRuntime, Refusal, Tracker, constants_use, dots, make_producer_plan,
    producer, steps,
};

struct PlannedAssembly {
    storage: AssemblyStorage,
    records: PlannedRecords,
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
        let (operations, written) = self.assemble(runtime, arena, frame, None)?;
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
        let (mut operations, written) = self.assemble(runtime, arena, frame, selected.clone())?;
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
        self.assemble(runtime, arena, frame, None)
            .map(|_operations| ())
            .map_err(|refusal| refusal.error)
    }

    /// Plans one frame into its operations and the render textures they write, and keeps nothing of
    /// what the frame writes: [`build`](Self::build) counts the writes once the frame is built, and
    /// [`check`](Self::check) never does.
    fn assemble(
        &mut self,
        runtime: &mut ProgramRuntime,
        arena: &ProgramArena,
        frame: &OffscreenFrame,
        selected: Option<(AuthoredProducer, producer::ProducerObservation)>,
    ) -> Result<(OffscreenOperations, Vec<TextureId>), Refusal> {
        let reporter = runtime.phase_reporter;
        let defaults = {
            let _phase = PhaseSpan::start(reporter, "build_targets");
            self.prepare_targets(runtime, arena, frame)?
        };
        let planned = {
            let _phase = PhaseSpan::start(reporter, "build_plan");
            self.plan_assembly(runtime, arena, frame, defaults, selected.as_ref())?
        };
        let _phase = PhaseSpan::start(reporter, "build_finish");
        self.finish_assembly(runtime, arena, frame, selected, planned)
    }

    fn plan_assembly(
        &mut self,
        runtime: &mut ProgramRuntime,
        arena: &ProgramArena,
        frame: &OffscreenFrame,
        defaults: DefaultBuffers,
        selected: Option<&(AuthoredProducer, producer::ProducerObservation)>,
    ) -> Result<PlannedAssembly, Refusal> {
        let alignment = runtime
            .device()
            .limits()
            .min_uniform_buffer_offset_alignment;
        let lease = arena.lease();
        let mut storage = AssemblyStorage {
            tracker: Tracker::reusing_keys(lease.clone(), self.finish_cache.begin(&lease)),
            constants: ConstantsPlan::new(alignment, self.constants_limits(runtime)),
            missing: BTreeSet::new(),
            counts: DrawCounts::default(),
            shares: Vec::new(),
        };
        let records = self.plan_records(runtime, frame, defaults, selected, &mut storage)?;
        Ok(PlannedAssembly { storage, records })
    }

    fn finish_assembly(
        &mut self,
        runtime: &mut ProgramRuntime,
        arena: &ProgramArena,
        frame: &OffscreenFrame,
        selected: Option<(AuthoredProducer, producer::ProducerObservation)>,
        planned: PlannedAssembly,
    ) -> Result<(OffscreenOperations, Vec<TextureId>), Refusal> {
        let mut storage = planned.storage;
        let records = planned.records;
        let planned_draws = records.steps.iter().map(steps::Step::planned_draws).sum();
        let (operations, upload_count) = self.finish_steps(runtime, &mut storage, records.steps)?;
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
            planned_draws,
            taps: records.taps,
            terminal: None,
            terminal_image: None,
            producer,
            #[cfg(feature = "test-support")]
            original_roster,
        };
        Ok((operations, written))
    }

    fn finish_steps(
        &mut self,
        runtime: &mut ProgramRuntime,
        storage: &mut AssemblyStorage,
        steps: Vec<steps::Step>,
    ) -> Result<(Vec<TypedOperation>, usize), OffscreenError> {
        let packing = PhaseSpan::start(runtime.phase_reporter, "build_pack");
        let (constants_keys, mut operations): (Vec<_>, Vec<_>) = self
            .upload_constants(
                runtime,
                &mut storage.tracker,
                &storage.constants,
                &mut storage.shares,
            )?
            .into_iter()
            .unzip();
        drop(packing);
        let upload_count = operations.len();
        let mut finish = Finish {
            runtime,
            tracker: &mut storage.tracker,
            pipelines: &mut self.pipelines,
            cache: &mut self.finish_cache,
            constants: constants_keys,
        };
        let finished = finish.operations(steps);
        self.finish_cache
            .end(storage.tracker.registry.finish_imports());
        operations.extend(finished?);
        Ok((operations, upload_count))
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
