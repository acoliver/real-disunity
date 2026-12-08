//! Builds and submits synchronous segments and resolves their dispatches and reads.

use std::ops::Range;
use std::time::Instant;

use worldrunner_render_program::unity::offscreen::frame::{OffscreenFrame, Record};
use worldrunner_world_simulation::graphics::{GraphicsSnapshot, OffscreenWork};

use super::{
    AdaptInputs, Assets, BufferWrite, DispatchTrace, FlushError, FlushOutcome, FrameWork, Gpu,
    GpuBuffers, OffscreenError, OffscreenHost, OffscreenOperations, PixelAnswer, Prepared, Probe,
    Report, Settling, Wanted, build, ids, parts, writes_screen,
};
use crate::offscreen::compute::ComputeDispatch;
use crate::offscreen::frame::{Adapted, is_test_render};
use crate::offscreen::pass_notes;
use crate::offscreen::render_textures::RenderTextures;

/// What running a flush's work produced.
struct Produced {
    writes: Vec<BufferWrite>,
    pixels: Vec<PixelAnswer>,
}

/// Whether `record` only sets the state the records after it draw with.
fn is_state(record: &Record) -> bool {
    matches!(record, Record::Globals(_))
}

/// `segment` with the last globals record before it in front, unless it starts with one: a
/// segment is built alone, and the globals in force at its start are set by an earlier segment.
fn with_globals(before: &[Record], segment: &[Record]) -> Vec<Record> {
    let mut records = Vec::with_capacity(segment.len() + 1);
    if !segment.first().is_some_and(is_state) {
        records.extend(before.iter().rev().find(|record| is_state(record)).cloned());
    }
    records.extend_from_slice(segment);
    records
}

impl OffscreenHost {
    /// Runs the work of `snapshot` to completion and returns the compute buffers it changed.
    ///
    /// # Errors
    /// Fails when the records do not build together or the GPU refuses the work. Earlier
    /// enqueued parts still take effect; no CPU results from this flush are applied.
    pub fn flush(
        &mut self,
        snapshot: &GraphicsSnapshot,
        assets: &dyn Assets,
    ) -> Result<FlushOutcome, FlushError> {
        self.flush_work(snapshot.into(), assets)
    }

    pub(crate) fn flush_work(
        &mut self,
        work: FrameWork<'_>,
        assets: &dyn Assets,
    ) -> Result<FlushOutcome, FlushError> {
        let metrics = crate::update_timing::Profile::enabled().then(|| {
            self.runtime.profile_pipeline_cache(true);
            self.runtime
                .set_phase_reporter(Some(crate::update_timing::renderer_phase));
            self.runtime.stats()
        });
        let snapshot = work.snapshot;
        let render_textures = work.render_textures();
        let live_before = self.runtime.live_bytes();
        let started = Instant::now();
        // The render textures a kernel writes need storage binding usage when they are made.
        let storage = self.compute.storage_textures(&self.runtime, snapshot);
        self.state.bind_as_storage(storage);
        // The materials' buffers go up before the frame is adapted, and a dispatch that binds one
        // of them finds it held.
        let mut buffers = GpuBuffers::default();
        let uploaded = {
            let _span = crate::update_timing::Profile::span("material_uploads");
            buffers.upload_material_buffers(&mut self.runtime, snapshot)
        };
        let mut gpu = Gpu {
            state: &mut self.state,
            runtime: &mut self.runtime,
        };
        let mut adapted = self.adapter.adapt_frame(
            work,
            assets,
            &mut gpu,
            AdaptInputs {
                probe: true,
                buffers: &uploaded.handles,
                settling: Settling::Wait,
                producer: None,
            },
        );
        adapted
            .report
            .count_many("materialbuffer:BufferUpload", uploaded.refused);
        let reclaimed = self.adapter.make_room(
            &mut self.state,
            &mut self.runtime,
            &adapted.frame,
            Settling::Wait,
        );
        adapted.report.reclaimed.add(reclaimed);
        adapted.report.phases.adapt = started.elapsed();
        let result = match adapted.ui_error.take() {
            Some(error) => Err(OffscreenError::Refused(error).into()),
            None => self.run(snapshot, render_textures, &mut adapted, &mut buffers),
        };
        let error = result.as_ref().err().map(ToString::to_string);
        // The buffers can go once the GPU has finished with them, and the next flush then
        // allocates on top of what is live, not of what this one released.
        for handle in buffers.handles() {
            let _ = self.runtime.release_buffer(handle);
        }
        self.settle();
        crate::update_timing::Profile::detail("sync_build_counts", || {
            let prior = metrics.expect("recording active at drain start");
            let now = self.runtime.stats();
            format!(
                "pipeline_hits={} pipelines_built={} bind_groups={}",
                now.pipeline_hits - prior.pipeline_hits,
                now.pipelines_built - prior.pipelines_built,
                now.bind_groups_built - prior.bind_groups_built
            )
        });
        if metrics.is_some() {
            self.runtime.profile_pipeline_cache(false);
            self.runtime.set_phase_reporter(None);
        }
        self.note("flush", live_before, &adapted.report, error);
        let report = self.adapter.recycle_frame(adapted);
        result.map(|produced| FlushOutcome {
            writes: produced.writes,
            pixels: produced.pixels,
            report,
        })
    }

    fn run(
        &mut self,
        snapshot: &GraphicsSnapshot,
        render_textures: RenderTextures<'_>,
        adapted: &mut Adapted,
        buffers: &mut GpuBuffers,
    ) -> Result<Produced, FlushError> {
        let placements = std::mem::take(&mut adapted.placements);
        let records = std::mem::take(&mut adapted.frame.records);
        let result = self.run_parts(
            snapshot,
            render_textures,
            adapted,
            buffers,
            &placements,
            &records,
        );
        adapted.placements = placements;
        adapted.frame.records = records;
        result
    }

    fn run_parts(
        &mut self,
        snapshot: &GraphicsSnapshot,
        render_textures: RenderTextures<'_>,
        adapted: &mut Adapted,
        buffers: &mut GpuBuffers,
        placements: &[crate::offscreen::frame::Placed],
        records: &[Record],
    ) -> Result<Produced, FlushError> {
        let mut built = 0;
        let mut from = 0;
        let mut pixels = Vec::new();
        for (index, until) in placements
            .iter()
            .map(|placed| placed.after)
            .chain(std::iter::once(records.len()))
            .enumerate()
        {
            // The parts before the last are built and submitted now, so their planned draws are
            // dropped before the next part plans its own.
            let mut parts = parts::split(&adapted.frame, records, from..until, self.draw_budget);
            let last = parts.pop().unwrap_or(from..until);
            built += self.submit_parts(records, &parts, adapted)?;
            from = until;
            // The first build also creates the render textures the dispatches bind.
            let skippable = index > 0 || placements.is_empty();
            let (mut operations, kept, wrote_screen) =
                self.build_last_part(records, last, skippable, adapted)?;
            built += kept;
            let work = placements.get(index).map(|placed| placed.work);
            let prepared = work.and_then(|work| {
                self.prepare(
                    snapshot,
                    render_textures,
                    work,
                    buffers,
                    &mut adapted.report,
                )
            });
            let probe = prepared.as_ref().and_then(|_| {
                let trace = adapted.report.traces.last()?;
                Some(Probe::plan(trace, &self.state, operations.as_mut()))
            });
            let wanted = work.and_then(|work| Wanted::of(&snapshot.work[work]));
            if let Some(wanted) = wanted {
                let region = wanted.copy_region(&self.state);
                adapted
                    .report
                    .reclaimed
                    .add(self.make_room_to_read(ids::render_texture(wanted.texture), region));
            }
            let submitted = Instant::now();
            let result = self.submit(
                operations,
                prepared.as_ref().zip(work),
                probe.as_ref(),
                wanted,
            )?;
            adapted.report.phases.submit += submitted.elapsed();
            self.note_screen_written(wrote_screen);
            let _span = crate::update_timing::Profile::span("read_resolve");
            result.resolve(
                self.runtime.device(),
                &mut adapted.report,
                &mut pixels,
                prepared.is_some(),
                probe,
            );
        }
        adapted.report.built = built;
        let writes = self.read_back(buffers, &mut adapted.report.traces)?;
        Ok(Produced { writes, pixels })
    }

    /// Builds the last part of a run, which the run's dispatch or read follows in its own
    /// submission. A part of state records alone builds nothing when `skippable`. Returns the
    /// operations, the records kept and whether they write the screen.
    fn build_last_part(
        &mut self,
        records: &[Record],
        part: Range<usize>,
        skippable: bool,
        adapted: &mut Adapted,
    ) -> Result<(Option<OffscreenOperations>, usize, bool), FlushError> {
        let segment = with_globals(&records[..part.start], &records[part]);
        if skippable && segment.iter().all(is_state) {
            return Ok((None, 0, false));
        }
        let (operations, kept, wrote_screen) =
            self.build_segment(&adapted.frame, segment, &mut adapted.report)?;
        Ok((Some(operations), kept, wrote_screen))
    }

    /// Builds and submits each of `parts` of `records` on its own, and returns how many of their
    /// records were kept. A later part that fails does not undo what an earlier one drew.
    fn submit_parts(
        &mut self,
        records: &[Record],
        parts: &[Range<usize>],
        adapted: &mut Adapted,
    ) -> Result<usize, FlushError> {
        let mut built = 0;
        for part in parts {
            let segment = with_globals(&records[..part.start], &records[part.clone()]);
            let (operations, kept, wrote_screen) =
                self.build_segment(&adapted.frame, segment, &mut adapted.report)?;
            built += kept;
            let submitted = Instant::now();
            self.submit(Some(operations), None, None, None)?;
            adapted.report.phases.submit += submitted.elapsed();
            self.note_screen_written(wrote_screen);
        }
        Ok(built)
    }

    /// Notes that a submitted part drew into the screen's colour.
    fn note_screen_written(&mut self, wrote_screen: bool) {
        // A later segment that fails does not undo what this one drew.
        self.screen_written |= wrote_screen;
        if wrote_screen {
            self.note_screen_flushed();
        }
    }

    fn build_segment(
        &mut self,
        frame: &OffscreenFrame,
        segment: Vec<Record>,
        report: &mut Report,
    ) -> Result<(OffscreenOperations, usize, bool), FlushError> {
        let mut part = Adapted {
            frame: OffscreenFrame {
                records: segment,
                ..frame.clone()
            },
            report: Report::default(),
            placements: Vec::new(),
            authored_producer: None,
            ui_error: None,
        };
        let built = build(&mut self.state, &mut self.runtime, &self.arena, &mut part);
        // A refused segment still tells how many refusals and probes it cost and how long.
        let kept = part
            .frame
            .records
            .iter()
            .filter(|record| {
                !is_test_render(record, &frame.probe.test_targets) && !is_state(record)
            })
            .count();
        let wrote_screen = writes_screen(&part.frame.records);
        report.absorb_failures(part.report);
        Ok((built?, kept, wrote_screen))
    }

    fn prepare(
        &mut self,
        snapshot: &GraphicsSnapshot,
        render_textures: RenderTextures<'_>,
        work: usize,
        buffers: &mut GpuBuffers,
        report: &mut Report,
    ) -> Option<Prepared> {
        let OffscreenWork::Dispatch {
            shader,
            kernel,
            groups,
            bindings,
        } = &snapshot.work[work]
        else {
            return None;
        };
        let mut trace = DispatchTrace::default();
        let prepared = self.compute.prepare(
            &mut self.runtime,
            &self.state,
            snapshot,
            buffers,
            ComputeDispatch {
                shader: *shader,
                kernel: *kernel,
                groups: *groups,
                bindings,
                render_textures,
            },
            &mut trace,
        );
        for texture in &mut trace.textures {
            for list in report
                .list_draws
                .iter()
                .filter(|list| Some(list.target) == texture.texture)
            {
                texture.camera_renders += 1;
                texture.camera_draws += list.drawn;
                texture.camera_unmatched += list.unmatched;
                texture.camera_missing_texture += list.missing_texture;
                texture.camera_missing_channel += list.missing_channel;
            }
            for (camera, pass) in report
                .camera_draws
                .iter()
                .zip(&report.camera_passes)
                .filter(|(camera, _)| Some(camera.target) == texture.texture)
            {
                texture.camera_renders += 1;
                texture.camera_draws += camera.drawn;
                texture.camera_unmatched += camera.unmatched;
                texture.camera_missing_texture += camera.missing_texture;
                texture.camera_missing_channel += camera.missing_channel;
                texture.camera_notes.push(format!(
                    "camera {:?} drew {} into color {:?} depth {:?}, states {:?}, without a \
                     value {:?}",
                    camera.camera,
                    camera.drawn,
                    pass.color,
                    pass.depth,
                    pass.states,
                    pass.without_value
                ));
                texture.camera_notes.extend(pass_notes::notes(pass));
                for source in pass_notes::sampled(pass) {
                    if !texture
                        .sampled
                        .iter()
                        .any(|held| held.texture == source.texture)
                    {
                        texture.sampled.push(source);
                    }
                }
            }
        }
        for pairing in &trace.pairings {
            *report.census.entry(pairing.clone()).or_default() += 1;
        }
        let outcome = match prepared {
            Ok(prepared) => Some(prepared),
            Err(name) => {
                let cause = format!("dispatch:{name}");
                report.count(&cause);
                if !trace.reason.is_empty() {
                    report
                        .examples
                        .entry(cause)
                        .or_insert_with(|| trace.reason.clone());
                }
                name.clone_into(&mut trace.outcome);
                None
            }
        };
        report.traces.push(trace);
        outcome
    }
}
