//! Builds and submits synchronous segments and resolves their dispatches and reads.

use std::ops::Range;
use std::time::Instant;

use crate::offscreen::render_textures::RenderTextures;
use worldrunner_render_program::runtime::RuntimeStats;
use worldrunner_render_program::unity::offscreen::frame::{OffscreenFrame, Record};
use worldrunner_render_program::unity::offscreen::{BuildKind, BuildOffer};
use worldrunner_world_simulation::graphics::{GraphicsSnapshot, OffscreenWork};

use super::{
    AdaptInputs, Assets, BufferWrite, DispatchTrace, FlushError, FlushOutcome, FrameWork, Gpu,
    OffscreenError, OffscreenHost, OffscreenOperations, PixelAnswer, Prepared, Probe, Report,
    Settling, Wanted, ids, parts,
};
use crate::offscreen::UiBatch;
use crate::offscreen::adapter::{Reclaiming, build_for};
use crate::offscreen::compute::{ComputeDispatch, ComputePrepareInputs};
use crate::offscreen::frame::{Adapted, is_test_render};
use crate::offscreen::pass_notes;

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
fn with_globals(before: &[Record], segment: &[Record], offset: usize) -> (Vec<Record>, usize) {
    let mut records = Vec::with_capacity(segment.len() + 1);
    let prefix = !segment.first().is_some_and(is_state) && before.iter().rev().any(is_state);
    if prefix {
        records.extend(before.iter().rev().find(|record| is_state(record)).cloned());
    }
    records.extend_from_slice(segment);
    (records, offset.saturating_sub(usize::from(prefix)))
}

/// A flush adapted on the caller's thread, before its build: what the build thread needs to
/// build, submit and read it back.
pub(crate) struct PendingFlush {
    snapshot: GraphicsSnapshot,
    adapted: AdaptedFlush,
}

/// What adapting a flush leaves for its build.
struct AdaptedFlush {
    adapted: Adapted,
    live_before: u64,
    metrics: Option<RuntimeStats>,
}

impl OffscreenHost {
    /// Runs the work of `snapshot` to completion on this thread and returns the compute buffers it
    /// changed. The player builds its flushes on its build thread instead.
    ///
    /// # Errors
    /// Fails when the records do not build together or the GPU refuses the work. Earlier
    /// enqueued parts still take effect; no CPU results from this flush are applied.
    #[cfg(test)]
    pub fn flush(
        &mut self,
        snapshot: &GraphicsSnapshot,
        assets: &dyn Assets,
    ) -> Result<FlushOutcome, FlushError> {
        self.flush_work(snapshot.into(), assets)
    }

    /// [`Self::flush`] with UI work of its own.
    #[cfg(test)]
    pub(crate) fn flush_work(
        &mut self,
        work: FrameWork<'_>,
        assets: &dyn Assets,
    ) -> Result<FlushOutcome, FlushError> {
        let (snapshot, render_textures) = (work.snapshot, work.render_textures());
        let adapted = self.adapt_flush_work(work, assets);
        self.build_flush(snapshot, render_textures, adapted)
    }

    /// Adapts the flush of `snapshot` on this thread: uploads the materials' buffers, maps the
    /// snapshot and makes room. The rest is [`Self::run_flush`].
    pub(crate) fn adapt_flush(
        &mut self,
        snapshot: GraphicsSnapshot,
        batch: UiBatch<'_>,
        assets: &dyn Assets,
    ) -> Box<PendingFlush> {
        let work = FrameWork {
            snapshot: &snapshot,
            ui: None,
            batch,
        };
        let adapted = self.adapt_flush_work(work, assets);
        Box::new(PendingFlush { snapshot, adapted })
    }

    /// Builds, submits and reads back a flush [`Self::adapt_flush`] adapted.
    ///
    /// # Errors
    /// As [`Self::flush`].
    pub(crate) fn run_flush(
        &mut self,
        pending: Box<PendingFlush>,
    ) -> Result<FlushOutcome, FlushError> {
        let PendingFlush { snapshot, adapted } = *pending;
        let render_textures = RenderTextures::new(&snapshot.render_textures, None);
        self.build_flush(&snapshot, render_textures, adapted)
    }

    fn adapt_flush_work(&mut self, work: FrameWork<'_>, assets: &dyn Assets) -> AdaptedFlush {
        let metrics = crate::update_timing::Profile::enabled().then(|| {
            self.runtime.profile_pipeline_cache(true);
            self.runtime
                .set_phase_reporter(Some(crate::update_timing::renderer_phase));
            self.runtime.stats()
        });
        let snapshot = work.snapshot;
        let live_before = self.runtime.live_bytes();
        let started = Instant::now();
        // The render textures a kernel writes need storage binding usage when they are made.
        let storage = self.compute.storage_textures(&self.runtime, snapshot);
        self.state.bind_as_storage(storage);
        // The materials' buffers go up before the frame is adapted, and a dispatch that binds one
        // of them finds it held.
        let uploaded = {
            let _span = crate::update_timing::Profile::span("material_uploads");
            self.game_buffers
                .upload_material_buffers(&mut self.runtime, snapshot)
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
        AdaptedFlush {
            adapted,
            live_before,
            metrics,
        }
    }

    fn build_flush(
        &mut self,
        snapshot: &GraphicsSnapshot,
        render_textures: RenderTextures<'_>,
        flush: AdaptedFlush,
    ) -> Result<FlushOutcome, FlushError> {
        #[cfg(test)]
        {
            self.built_on = Some(std::thread::current().id());
        }
        let AdaptedFlush {
            mut adapted,
            live_before,
            metrics,
        } = flush;
        let result = match adapted.ui_error.take() {
            Some(error) => Err(OffscreenError::Refused(error).into()),
            None => self.run(snapshot, render_textures, &mut adapted),
        };
        let error = result.as_ref().err().map(ToString::to_string);
        self.game_buffers.release_constants(&mut self.runtime);
        self.settle();
        if let Some(prior) = metrics {
            self.note_flush_counts(prior, &adapted);
        }
        self.note("flush", live_before, &adapted.report, error);
        let report = self.adapter.recycle_frame(adapted);
        result.map(|produced| FlushOutcome {
            writes: produced.writes,
            pixels: produced.pixels,
            report,
        })
    }

    /// Notes the pipelines and bind groups a profiled flush built, and stops profiling them.
    fn note_flush_counts(&mut self, prior: RuntimeStats, adapted: &Adapted) {
        crate::update_timing::Profile::detail("sync_build_counts", || {
            let now = self.runtime.stats();
            format!(
                "pipeline_hits={} pipelines_built={} bind_groups={} segment_builds={} renderers={} materials={}",
                now.pipeline_hits - prior.pipeline_hits,
                now.pipelines_built - prior.pipelines_built,
                now.bind_groups_built - prior.bind_groups_built,
                adapted.report.phases.builds,
                adapted.frame.renderers.len(),
                adapted.frame.materials.len()
            )
        });
        self.runtime.profile_pipeline_cache(false);
        self.runtime.set_phase_reporter(None);
    }

    fn run(
        &mut self,
        snapshot: &GraphicsSnapshot,
        render_textures: RenderTextures<'_>,
        adapted: &mut Adapted,
    ) -> Result<Produced, FlushError> {
        let placements = std::mem::take(&mut adapted.placements);
        let records = std::mem::take(&mut adapted.frame.records);
        let result = self.run_parts(snapshot, render_textures, adapted, &placements, &records);
        self.state.finish_sync_frame(records.len());
        adapted.placements = placements;
        adapted.frame.records = records;
        result
    }

    fn reserve_read(&mut self, wanted: Option<Wanted>, report: &mut Report) {
        if let Some(wanted) = wanted {
            let region = wanted.copy_region(&self.state);
            report
                .reclaimed
                .add(self.make_room_to_read(ids::render_texture(wanted.texture), region));
        }
    }

    fn run_parts(
        &mut self,
        snapshot: &GraphicsSnapshot,
        render_textures: RenderTextures<'_>,
        adapted: &mut Adapted,
        placements: &[crate::offscreen::frame::Placed],
        records: &[Record],
    ) -> Result<Produced, FlushError> {
        let mut built = 0;
        let mut from = 0;
        let mut pixels = Vec::new();
        // Only dispatches write buffers, so the last one's submission can copy them all.
        let last_dispatch = placements.iter().rposition(|placed| {
            matches!(snapshot.work[placed.work], OffscreenWork::Dispatch { .. })
        });
        let mut buffers = None;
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
            let (mut operations, kept) = self.build_last_part(records, last, skippable, adapted)?;
            built += kept;
            let work = placements.get(index).map(|placed| placed.work);
            let prepared = work.and_then(|work| {
                self.prepare(snapshot, render_textures, work, &mut adapted.report)
            });
            let probe = prepared.as_ref().and_then(|_| {
                let trace = adapted.report.traces.last()?;
                Some(Probe::plan(trace, &self.state, operations.as_mut()))
            });
            let wanted = work.and_then(|work| Wanted::of(&snapshot.work[work]));
            self.reserve_read(wanted, &mut adapted.report);
            let submitted = Instant::now();
            let mut result = self.submit(
                operations,
                prepared.as_ref().zip(work),
                probe.as_ref(),
                wanted,
                last_dispatch == Some(index),
            )?;
            buffers = buffers.or(result.buffers.take());
            adapted.report.phases.submit += submitted.elapsed();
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
        let writes = self.read_back(snapshot, &mut adapted.report.traces, buffers)?;
        Ok(Produced { writes, pixels })
    }

    /// Builds the last part of a run, which the run's dispatch or read follows in its own
    /// submission. A part of state records alone builds nothing when `skippable`. Returns the
    /// operations and the number of records kept.
    fn build_last_part(
        &mut self,
        records: &[Record],
        part: Range<usize>,
        skippable: bool,
        adapted: &mut Adapted,
    ) -> Result<(Option<OffscreenOperations>, usize), FlushError> {
        let (segment, record_offset) =
            with_globals(&records[..part.start], &records[part.clone()], part.start);
        if skippable && segment.iter().all(is_state) {
            return Ok((None, 0));
        }
        let (operations, kept) = self.build_segment(
            &mut adapted.frame,
            segment,
            record_offset,
            &mut adapted.report,
        )?;
        Ok((Some(operations), kept))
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
            let (segment, record_offset) =
                with_globals(&records[..part.start], &records[part.clone()], part.start);
            let (operations, kept) = self.build_segment(
                &mut adapted.frame,
                segment,
                record_offset,
                &mut adapted.report,
            )?;
            built += kept;
            let submitted = Instant::now();
            self.submit(Some(operations), None, None, None, false)?;
            adapted.report.phases.submit += submitted.elapsed();
        }
        Ok(built)
    }

    fn build_segment(
        &mut self,
        frame: &mut OffscreenFrame,
        segment: Vec<Record>,
        record_offset: usize,
        report: &mut Report,
    ) -> Result<(OffscreenOperations, usize), FlushError> {
        with_segment(frame, segment, |part| {
            let built = build_for(
                &mut self.state,
                &mut self.runtime,
                &self.arena,
                part,
                BuildOffer {
                    kind: BuildKind::Sync,
                    record_offset,
                    retain_selections: true,
                    ..BuildOffer::default()
                },
                Some(Reclaiming {
                    adapter: &mut self.adapter,
                    settling: Settling::Wait,
                }),
            );
            // A refused segment still contributes its diagnostics.
            let kept = part
                .frame
                .records
                .iter()
                .filter(|record| {
                    !is_test_render(record, &part.frame.probe.test_targets) && !is_state(record)
                })
                .count();
            report.absorb_failures(std::mem::take(&mut part.report));
            Ok((built?, kept))
        })
    }

    fn prepare(
        &mut self,
        snapshot: &GraphicsSnapshot,
        render_textures: RenderTextures<'_>,
        work: usize,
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
        let prepared = self.compute.prepare(ComputePrepareInputs {
            runtime: &mut self.runtime,
            state: &self.state,
            snapshot,
            buffers: &mut self.game_buffers,
            dispatch: ComputeDispatch {
                shader: *shader,
                kernel: *kernel,
                groups: *groups,
                bindings,
                render_textures,
            },
            trace: &mut trace,
        });
        add_camera_trace(&mut trace, report);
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

fn add_camera_trace(trace: &mut DispatchTrace, report: &mut Report) {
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
}

/// Lend the read-only scene tables to one build. Refusal isolation can prune records,
/// taps, render textures and later reads, so each part owns those collections.
/// Restore the tables before propagating either success or failure to the caller.
fn with_segment<T>(
    frame: &mut OffscreenFrame,
    segment: Vec<Record>,
    run: impl FnOnce(&mut Adapted) -> T,
) -> T {
    let mut part = Adapted {
        frame: OffscreenFrame {
            records: segment,
            renderers: std::mem::take(&mut frame.renderers),
            cameras: std::mem::take(&mut frame.cameras),
            materials: std::mem::take(&mut frame.materials),
            ..frame.clone()
        },
        report: Report::default(),
        placements: Vec::new(),
        authored_producer: None,
        record_ordinals: None,
        ui_error: None,
    };
    let result = run(&mut part);
    frame.renderers = part.frame.renderers;
    frame.cameras = part.frame.cameras;
    frame.materials = part.frame.materials;
    result
}

#[cfg(test)]
#[path = "../tests/flush/segment_recovery.rs"]
mod segment_recovery;

#[cfg(test)]
#[path = "../tests/flush/build_retry.rs"]
mod build_retry;

#[cfg(test)]
mod tests {
    use super::*;
    use worldrunner_render_program::ids::{MeshId, RendererId};
    use worldrunner_render_program::unity::offscreen::frame::Renderer;

    #[test]
    fn synchronous_parts_borrow_renderer_storage_and_isolate_refusals() {
        let mut frame = OffscreenFrame::default();
        let id = RendererId(1);
        frame.renderers.insert(
            id,
            Renderer {
                revision: 0,
                mesh: MeshId(2),
                layer: 1,
                materials: std::sync::Arc::default(),
                block: std::sync::Arc::default(),
                slot_blocks: std::sync::Arc::default(),
                per_draw: std::sync::Arc::default(),
            },
        );
        frame.taps.push(0);
        let original = std::ptr::from_ref(&frame.renderers[&id]);
        let segment = vec![Record::Globals(std::sync::Arc::default())];
        let result = with_segment(&mut frame, segment.clone(), |part| {
            assert_eq!(original, std::ptr::from_ref(&part.frame.renderers[&id]));
            assert_eq!(part.frame.records, segment);
            part.frame.taps.clear();
            part.frame.records.clear();
            Err::<(), _>("refused")
        });
        assert_eq!(result, Err("refused"));
        assert_eq!(frame.taps, [0]);
        assert!(frame.records.is_empty());
        with_segment(&mut frame, segment, |part| {
            assert_eq!(part.frame.taps, [0]);
            assert_eq!(original, std::ptr::from_ref(&part.frame.renderers[&id]));
        });
    }
}

#[cfg(test)]
#[path = "replay_metrics_test.rs"]
mod replay_metrics_test;
