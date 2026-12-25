//! Builds the typed tails on the ordinary segment's resource timeline, then submits the packet.

use super::{
    BufferWrite, Copied, DispatchTrace, FlushError, OffscreenError, OffscreenHost,
    OffscreenOperations, Prepared, Probe, ProgramError, Submitted, Wanted, ids, pixels,
};
use crate::offscreen::compute::nonzero_words;
use worldrunner_world_simulation::graphics::GraphicsSnapshot;

impl OffscreenHost {
    pub(super) fn submit(
        &mut self,
        operations: Option<OffscreenOperations>,
        dispatch: Option<(&Prepared, usize)>,
        probe: Option<&Probe>,
        wanted: Option<Wanted>,
    ) -> Result<Submitted, FlushError> {
        if operations.is_none() && dispatch.is_none() && wanted.is_none() {
            return Ok(Submitted::default());
        }
        let mut operations = operations.unwrap_or_else(|| self.empty_segment());
        let before = probe.map(|probe| probe.record(&self.runtime, &mut operations));
        if let Some((dispatch, ordinal)) = dispatch {
            operations.dispatch(&mut self.runtime, dispatch.request(), ordinal_id(ordinal)?)?;
        }
        let read = wanted.map(|wanted| self.copy_for(wanted, &mut operations));
        let submission = self.enqueue(operations)?;
        Ok(Submitted {
            before,
            read,
            submission: Some(submission),
        })
    }

    fn empty_segment(&self) -> OffscreenOperations {
        OffscreenOperations::empty_segment(&self.runtime, &self.arena)
    }

    fn enqueue(
        &mut self,
        operations: OffscreenOperations,
    ) -> Result<wgpu::SubmissionIndex, FlushError> {
        let admission = crate::update_timing::Profile::span("admission");
        let frame = self
            .runtime
            .authority()
            .begin(self.runtime.device())
            .map_err(ProgramError::from)?;
        let admitted = operations.admit(&frame)?;
        drop(admission);
        let screen = self.state.texture_handle(ids::screen_color());
        let writer = screen.and_then(|handle| {
            self.runtime
                .gpu_texture(handle)
                .ok()
                .and_then(|texture| admitted.texture_writer(&texture, 0, 0))
                .map(|writer| (handle, writer))
        });
        let prepared = {
            let _span = crate::update_timing::Profile::span("encode");
            admitted.prepare_authored(frame)?
        };
        let _span = crate::update_timing::Profile::span("gpu_submit");
        let submitted = prepared.submit().map_err(ProgramError::from)?;
        let serial = submitted.serial();
        let index = submitted.index().map_err(ProgramError::from)?;
        if let Some((handle, writer)) = writer {
            self.screen_flushed = Some((handle, serial, writer));
            self.screen_written = true;
        }
        Ok(index)
    }

    fn copy_for(
        &self,
        wanted: Wanted,
        operations: &mut OffscreenOperations,
    ) -> Result<Copied, String> {
        let handle = self
            .state
            .texture_handle(ids::render_texture(wanted.texture))
            .ok_or(pixels::REFUSED_NO_TEXTURE)?;
        let region = wanted.copy_region(&self.state);
        let copy = operations
            .read_runtime_texture(
                &self.runtime,
                handle,
                "flush pixel readback",
                u32::try_from(wanted.request).unwrap_or(u32::MAX),
                region,
            )
            .map_err(|error| match error {
                OffscreenError::Program(error) => pixels::no_copy(&error),
                other => other.to_string(),
            })?;
        crate::update_timing::Profile::detail("pixel_read_staging_bytes", || {
            copy.staging_bytes().to_string()
        });
        Ok(Copied::new(wanted, copy, region.is_some()))
    }

    /// The final submission copies every bound buffer. Only changed contents return to the host.
    pub(super) fn read_back(
        &mut self,
        snapshot: &GraphicsSnapshot,
        traces: &mut [DispatchTrace],
    ) -> Result<Vec<BufferWrite>, FlushError> {
        let mut bound = self.game_buffers.bound().peekable();
        if bound.peek().is_none() {
            return Ok(Vec::new());
        }
        let mut operations = self.empty_segment();
        let mut pending = Vec::new();
        for (ordinal, (id, handle)) in bound.enumerate() {
            let read =
                operations.read_runtime_buffer(&self.runtime, handle, ordinal_id(ordinal)?)?;
            pending.push((id, read));
        }
        let submission = self.enqueue(operations)?;
        let mut writes = Vec::new();
        for (id, read) in pending {
            let original = &snapshot.compute_buffers[&id];
            let mut bytes = {
                let _span = crate::update_timing::Profile::span("compute_read_resolve");
                read.resolve(submission.clone())?
            };
            #[cfg(test)]
            {
                self.game_buffers.readbacks[0] += 1;
                self.game_buffers.readbacks[1] += bytes.len();
            }
            bytes.truncate(original.contents.len());
            for trace in traces.iter_mut().filter(|trace| trace.outcome == "ran") {
                for buffer in trace
                    .buffers
                    .iter_mut()
                    .filter(|buffer| buffer.id == Some(id))
                {
                    buffer.nonzero_after = Some(nonzero_words(&bytes));
                    trace.read_back = true;
                }
            }
            if bytes == original.contents {
                self.game_buffers
                    .confirm_unchanged(id, original.generation)?;
            } else {
                writes.push(BufferWrite { id, bytes });
            }
        }
        Ok(writes)
    }
}

fn ordinal_id(ordinal: usize) -> Result<u32, ProgramError> {
    u32::try_from(ordinal)
        .map_err(|_| ProgramError::InvalidAllocation("flush work ordinal exceeds u32"))
}

#[cfg(test)]
mod tests {
    use super::ordinal_id;

    #[test]
    fn ordinal_ids_reject_values_outside_the_gpu_id_range() {
        assert_eq!(ordinal_id(u32::MAX as usize).unwrap(), u32::MAX);
        if usize::BITS > u32::BITS {
            assert!(ordinal_id(u32::MAX as usize + 1).is_err());
        }
    }
}
