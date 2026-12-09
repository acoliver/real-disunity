use std::{cell::RefCell, rc::Rc};
use worldrunner_render_gpu::submission::chronology::{
    EmissionToken, EventTag, IncompleteEmission, RecorderError, begin_active_emission,
};
use worldrunner_render_gpu::submission::{Publications, TransactionStatus};

use crate::contracts::AccessMode;

use super::{
    Append, AttachmentLoad, Capture, CheckedView, CompiledOperations, InvocationGuard,
    NativeDrawCommand, NativeOperationKind, NativeOperationRow, NativeTextureBufferCopy, RasterId,
    RasterSnapshot, ResourceUse, TypedOperation, TypedWork, raster_snapshot, refusal,
};

impl InvocationGuard {
    pub(in crate::contracts::operations) fn begin_emission(
        &self,
        encoder: &wgpu::CommandEncoder,
    ) -> Option<Result<IncompleteEmission, RecorderError>> {
        let capture = self.capture.borrow();
        begin_active_emission(&capture.publications, encoder, EventTag::NativeOperation)
    }

    pub(in crate::contracts::operations) fn after_compiled(
        &mut self,
        packet: &CompiledOperations,
        index: usize,
        staging: &[Option<wgpu::Buffer>],
        emission: Option<Result<IncompleteEmission, RecorderError>>,
        encoder: &wgpu::CommandEncoder,
    ) {
        let emission_token = self.commit_emission(emission, encoder);
        let (Some((textures, buffers)), Some(staging)) =
            (packet.operation_accesses(index), staging.get(index))
        else {
            refusal();
            return;
        };
        self.append(&Append {
            packet,
            operation: &packet.operations()[index],
            index,
            textures,
            buffers,
            staging: staging.as_ref(),
            emission_token,
            encoder,
        });
    }

    pub(in crate::contracts::operations) fn commit_emission(
        &self,
        emission: Option<Result<IncompleteEmission, RecorderError>>,
        encoder: &wgpu::CommandEncoder,
    ) -> Option<EmissionToken> {
        match emission {
            None => None,
            Some(Err(_)) => {
                refusal();
                None
            }
            Some(Ok(emission)) => {
                let result = {
                    let capture = self.capture.borrow();
                    emission.commit(&capture.publications, encoder)
                };
                if let Ok(token) = result {
                    Some(token)
                } else {
                    refusal();
                    None
                }
            }
        }
    }

    pub(in crate::contracts::operations) fn append(&mut self, append: &Append<'_>) {
        let Append {
            packet,
            operation,
            index,
            textures,
            buffers,
            staging,
            emission_token,
            ..
        } = *append;
        let mut state = self.capture.borrow_mut();
        let Some(draws) = self.admit_append(&mut state, append) else {
            return;
        };
        if matches!(&operation.work, TypedWork::Raster(_)) {
            state.lifecycle.refusal();
            state.rows.clear();
            return;
        }
        let Ok(raster) = live_raster_snapshot(operation, textures) else {
            state.lifecycle.refusal();
            state.rows.clear();
            return;
        };
        let (kind, texture_buffer_copy) = describe_work(&operation.work);
        state.rows.push(NativeOperationRow {
            invocation: self.native_id,
            ordinal: index,
            emission_token,
            kind,
            texture_buffer_copy,
            textures: textures.to_vec(),
            buffers: buffers.to_vec(),
            staging: staging.cloned(),
            raster_bindings: operation.raster().map(|pass| pass.bindings.clone()),
            draws,
            id: operation.id,
            packet: std::ptr::from_ref(packet).addr(),
            operation: std::ptr::from_ref(operation).addr(),
            raster,
        });
    }

    fn admit_append(
        &self,
        state: &mut Capture,
        append: &Append<'_>,
    ) -> Option<Vec<NativeDrawCommand>> {
        let Append {
            packet,
            operation,
            index,
            encoder,
            ..
        } = *append;
        let authenticated = Publications::for_encoder(encoder).is_ok_and(|root| {
            root.status() == TransactionStatus::Preparing
                && root.authority().same_authority(&state.authority)
                && root.same_transaction(&state.publications)
                && std::ptr::from_ref(encoder).addr() == state.encoder
        });
        if !authenticated {
            reject_append(state);
            return None;
        }
        let Some(active) = state.active.last_mut() else {
            reject_append(state);
            return None;
        };
        if active.id != self.native_id || index != active.next || index >= active.expected {
            reject_append(state);
            return None;
        }
        let Some(packet_operation) = packet.operations.get(index) else {
            reject_append(state);
            return None;
        };
        if !std::ptr::eq(operation, packet_operation) {
            reject_append(state);
            return None;
        }
        let draw_events = std::mem::take(&mut active.draws);
        let draw_operation = active.draw_operation.take();
        let Some(draws) = validate_draw_events(operation, index, draw_operation, draw_events)
        else {
            reject_append(state);
            return None;
        };
        let token = state.transaction_token;
        let root = state.encoder as u64;
        if state
            .lifecycle
            .append(self.id, root, token, index, index as u64)
            .is_err()
        {
            state.rows.clear();
            return None;
        }
        let Some(active) = state.active.last_mut() else {
            reject_append(state);
            return None;
        };
        let Some(next) = active.next.checked_add(1) else {
            reject_append(state);
            return None;
        };
        active.next = next;
        Some(draws)
    }

    pub(in crate::contracts::operations) fn finish(mut self) {
        let mut state = self.capture.borrow_mut();
        let valid = state
            .active
            .last()
            .is_some_and(|active| active.id == self.native_id && active.next == active.expected);
        if !valid || state.lifecycle.finish(self.id).is_err() {
            state.lifecycle.refusal();
            state.rows.clear();
        }
        if valid {
            state.active.pop();
            self.finished = true;
        }
    }
}

fn reject_append(state: &mut Capture) {
    state.lifecycle.refusal();
    state.rows.clear();
}

impl Drop for InvocationGuard {
    fn drop(&mut self) {
        if !self.finished {
            let mut state = self.capture.borrow_mut();
            state.lifecycle.abort(self.id);
            state.rows.clear();
            if state
                .active
                .last()
                .is_some_and(|active| active.id == self.native_id)
            {
                state.active.pop();
            }
        }
    }
}

pub(super) type LiveRasterSnapshot =
    RasterSnapshot<RasterId, CheckedView, AttachmentLoad, wgpu::StoreOp>;

struct InvalidRasterSnapshot;

fn live_raster_snapshot(
    operation: &TypedOperation,
    accesses: &[ResourceUse],
) -> Result<Option<LiveRasterSnapshot>, InvalidRasterSnapshot> {
    let Some(pass) = operation.raster() else {
        return Ok(None);
    };
    if pass.id != operation.id {
        return Err(InvalidRasterSnapshot);
    }
    let raster = RasterSnapshot {
        id: pass.id,
        bindings: pass.bindings.len(),
        colors: pass
            .colors
            .iter()
            .map(|color| {
                color
                    .as_ref()
                    .map(|color| raster_snapshot::ColorAttachment {
                        view: color.view.clone(),
                        before: color.before,
                        load: color.load,
                        store: color.store,
                        resolve: color.resolve.clone(),
                    })
            })
            .collect(),
        depth: pass
            .depth
            .as_ref()
            .map(|depth| raster_snapshot::DepthAttachment {
                view: depth.view.clone(),
                before: depth.before,
                load: depth.load,
                store: depth.store,
                read_only: depth.read_only,
            }),
    };
    if !raster
        .writers()
        .all(|(view, _)| checked_writer_access(view, accesses))
    {
        return Err(InvalidRasterSnapshot);
    }
    Ok(Some(raster))
}

fn validate_draw_events(
    operation: &TypedOperation,
    index: usize,
    draw_operation: Option<usize>,
    events: Vec<(usize, NativeDrawCommand)>,
) -> Option<Vec<NativeDrawCommand>> {
    let TypedWork::Draws { draws, .. } = &operation.work else {
        return (events.is_empty() && draw_operation == Some(index)).then(Vec::new);
    };
    if draw_operation != Some(index) || events.len() != draws.len() {
        return None;
    }
    events
        .into_iter()
        .zip(draws)
        .map(|((event_index, command), draw)| {
            (event_index == index && command.draw_identity == std::ptr::from_ref(draw).addr())
                .then_some(command)
        })
        .collect()
}

fn checked_writer_access(view: &CheckedView, accesses: &[ResourceUse]) -> bool {
    accesses.iter().any(|usage| {
        usage.access != AccessMode::Read
            && usage.view.allocation() == view.allocation()
            && usage.view.version() == view.version()
            && usage.view.range() == view.range()
            && usage.view.dimension() == view.dimension()
            && usage.view.format() == view.format()
            && usage.view.usage() == view.usage()
    })
}

pub(super) fn fault(capture: &Rc<RefCell<Capture>>) {
    let mut capture = capture.borrow_mut();
    capture.lifecycle.refusal();
    capture.rows.clear();
}

fn describe_work(work: &TypedWork) -> (NativeOperationKind, Option<NativeTextureBufferCopy>) {
    match work {
        TypedWork::Raster(_) => (NativeOperationKind::Raster, None),
        TypedWork::Draws { .. } => (NativeOperationKind::Draws, None),
        TypedWork::Resolve { .. } => (NativeOperationKind::Resolve, None),
        TypedWork::Fullscreen { .. } => (NativeOperationKind::Fullscreen, None),
        TypedWork::Compute { .. } => (NativeOperationKind::Compute, None),
        TypedWork::CopyBuffer { .. } => (NativeOperationKind::CopyBuffer, None),
        TypedWork::Upload { .. } => (NativeOperationKind::Upload, None),
        TypedWork::CopyTexture { .. } => (NativeOperationKind::CopyTexture, None),
        TypedWork::CopyBufferToTexture { .. } => (NativeOperationKind::CopyBufferToTexture, None),
        TypedWork::CopyTextureToBuffer {
            source,
            destination,
            bytes_per_row,
            rows_per_image,
        } => (
            NativeOperationKind::CopyTextureToBuffer,
            Some(NativeTextureBufferCopy {
                source: source.clone(),
                destination: destination.clone(),
                bytes_per_row: *bytes_per_row,
                rows_per_image: *rows_per_image,
            }),
        ),
        TypedWork::ReadbackBuffer { .. } => (NativeOperationKind::ReadbackBuffer, None),
        TypedWork::ReadbackTexture {
            source,
            destination,
            bytes_per_row,
            rows_per_image,
        } => (
            NativeOperationKind::ReadbackTexture,
            Some(NativeTextureBufferCopy {
                source: source.clone(),
                destination: destination.clone(),
                bytes_per_row: *bytes_per_row,
                rows_per_image: *rows_per_image,
            }),
        ),
    }
}
