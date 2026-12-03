use std::{
    cell::RefCell,
    marker::PhantomData,
    rc::Rc,
    sync::atomic::{AtomicU64, Ordering},
};

use worldrunner_render_gpu::submission::chronology::{
    EmissionToken, EventTag, IncompleteEmission, RecorderError, begin_active_emission,
};
use worldrunner_render_gpu::submission::{Publications, SubmissionAuthority, TransactionStatus};

use super::super::{AccessMode, CheckedView, RasterId};
use super::{
    BufferUse, BufferView, CompiledOperations, ContractError, ResourceUse, TextureCopy,
    TypedOperation, TypedWork,
};
use crate::AttachmentLoad;
#[path = "trace_identity.rs"]
mod identity;

#[path = "native_raster_snapshot.rs"]
mod raster_snapshot;
use raster_snapshot::RasterSnapshot;
#[path = "paired_trace_state.rs"]
mod lifecycle;

thread_local! {
    static ACTIVE: RefCell<Option<Rc<RefCell<Capture>>>> = const { RefCell::new(None) };
}

static NEXT_INVOCATION: AtomicU64 = AtomicU64::new(1);
static NEXT_CAPTURE: AtomicU64 = AtomicU64::new(1);

/// Borrowed arguments for one native trace append, preserving the encode-loop observations.
pub(super) struct Append<'a> {
    pub packet: &'a CompiledOperations,
    pub operation: &'a TypedOperation,
    pub index: usize,
    pub textures: &'a [ResourceUse],
    pub buffers: &'a [BufferUse],
    pub staging: Option<&'a wgpu::Buffer>,
    pub emission_token: Option<EmissionToken>,
    pub encoder: &'a wgpu::CommandEncoder,
}

/// Actual typed-work variant observed at the original native encode site.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NativeOperationKind {
    Raster,
    Draws,
    Resolve,
    Fullscreen,
    Compute,
    CopyBuffer,
    Upload,
    CopyTexture,
    CopyBufferToTexture,
    CopyTextureToBuffer,
    ReadbackBuffer,
    ReadbackTexture,
}

/// Typed endpoint and layout evidence for a texture-to-buffer operation.
/// The configured checked draw whose command returned from the original render-pass callback.
#[derive(Clone)]
pub struct NativeDrawCommand {
    pub draw_identity: usize,
    pub checked_draw: super::super::CheckedDraw,
    pub pipeline: wgpu::RenderPipeline,
    pub geometry: super::super::DrawGeometry,
    pub bindings: Vec<super::super::CheckedBindings>,
    pub atlas_ranges: Option<(std::ops::Range<u32>, std::ops::Range<u32>)>,
    pub(crate) live_pass: Option<super::LiveDrawPass>,
}

#[derive(Clone)]
pub struct NativeTextureBufferCopy {
    pub source: TextureCopy,
    pub destination: BufferView,
    pub bytes_per_row: u32,
    pub rows_per_image: u32,
}

/// One operation as it actually returned from the native encoder loop.
#[derive(Clone)]
pub struct NativeOperationRow {
    pub invocation: u64,
    pub ordinal: usize,
    pub emission_token: Option<EmissionToken>,
    pub kind: NativeOperationKind,
    pub texture_buffer_copy: Option<NativeTextureBufferCopy>,
    pub textures: Vec<ResourceUse>,
    pub buffers: Vec<BufferUse>,
    pub staging: Option<wgpu::Buffer>,
    pub raster_bindings: Option<Vec<super::super::CheckedBindings>>,
    pub draws: Vec<NativeDrawCommand>,
    id: RasterId,
    packet: usize,
    operation: usize,
    raster: Option<RasterSnapshot<RasterId, CheckedView, AttachmentLoad, wgpu::StoreOp>>,
}
fn actual_descriptor_shape_matches(live: &super::LiveDrawPass) -> bool {
    live.actual_color_count == 1
        && live.actual_slot0_occupied
        && live.colors.len() == 1
        && !live.features.has_depth
        && !live.features.has_timestamps
        && !live.features.has_occlusion_query
        && !live.features.has_multiview
        && !live.attachments.has_resolve
        && !live.attachments.has_depth_slice
}

fn has_typed_color(color: &super::LiveDrawColor) -> bool {
    color.has_typed_color
        && color.allocation.is_some()
        && color.range.is_some()
        && color.typed_load.is_some()
        && color.typed_store.is_some()
}

fn live_draw_matches(
    live: &super::LiveDrawPass,
    view: &CheckedView,
    expected_pass: RasterId,
    before: Option<u32>,
    load: &AttachmentLoad,
    store: &wgpu::StoreOp,
) -> bool {
    if live.raster_id != expected_pass
        || !actual_descriptor_shape_matches(live)
        || live.binding_count != 0
    {
        return false;
    }
    let Some(Some(color)) = live.colors.first() else {
        return false;
    };
    let (Some(allocation), Some(range), Some(typed_load), Some(typed_store)) = (
        color.allocation,
        color.range.as_ref(),
        color.typed_load,
        color.typed_store,
    ) else {
        return false;
    };
    let load_matches =
        typed_load == *load && super::descriptor_load_matches(typed_load, &color.descriptor_load);
    std::ptr::eq(color.typed_view_identity, color.descriptor_view_identity)
        && has_typed_color(color)
        && allocation == view.allocation()
        && range == view.range()
        && color.typed_before == before
        && typed_store == *store
        && color.descriptor_store == typed_store
        && !color.has_resolve
        && !color.has_depth_slice
        && load_matches
}

/// One observed color attachment and its optional resolve view.
type ColorAttachment<'a> = (
    &'a CheckedView,
    Option<u32>,
    &'a AttachmentLoad,
    &'a wgpu::StoreOp,
    Option<&'a CheckedView>,
);
/// One observed depth attachment and its read-only fact.
type DepthAttachment<'a> = (
    &'a CheckedView,
    Option<u32>,
    &'a AttachmentLoad,
    &'a wgpu::StoreOp,
    bool,
);

impl NativeOperationRow {
    pub const fn raster_id(&self) -> RasterId {
        self.id
    }

    pub fn operation<'a>(&self, packet: &'a CompiledOperations) -> Option<&'a TypedOperation> {
        (std::ptr::from_ref(packet).addr() == self.packet)
            .then(|| {
                identity::exact_item(
                    &packet.operations,
                    packet.operations.as_ptr().addr(),
                    self.ordinal,
                    self.operation,
                )
            })
            .flatten()
    }

    /// Typed attachment facts copied while the original operation is still live.
    pub fn raster_pass_id(&self) -> Option<RasterId> {
        self.raster.as_ref().map(|raster| raster.id)
    }

    /// `None` means no raster pass; `Some(0)` means an empty color table.
    pub fn color_attachment_count(&self) -> Option<usize> {
        self.raster.as_ref().map(|raster| raster.colors.len())
    }

    pub fn raster_binding_count(&self) -> Option<usize> {
        self.raster.as_ref().map(|raster| raster.bindings)
    }

    pub fn raster_bindings(&self) -> Option<&[super::super::CheckedBindings]> {
        self.raster_bindings.as_deref()
    }

    pub fn single_checked_atlas_draw(&self, expected_pass: RasterId) -> Option<&NativeDrawCommand> {
        if self.kind != NativeOperationKind::Draws
            || self.id != expected_pass
            || self.id != self.raster_pass_id()?
            || self.color_attachment_count()? != 1
            || self.depth_attachment()?.is_some()
            || self.raster_binding_count()? != 0
            || !self.raster_bindings()?.is_empty()
            || self.draws.len() != 1
        {
            return None;
        }
        let (view, before, load, store, resolve) = self.color_attachment(0)??;
        let draw = &self.draws[0];
        let (elements, instances) = draw.atlas_ranges.as_ref()?;
        (before.is_none()
            && matches!(load, AttachmentLoad::ClearColor(_))
            && *store == wgpu::StoreOp::Store
            && resolve.is_none()
            && draw.bindings.is_empty()
            && draw.geometry.vertex_buffers.is_empty()
            && draw.geometry.index.is_none()
            && draw.geometry.base_vertex == 0
            && elements == &(0..3)
            && instances == &(0..1)
            && draw.checked_draw.checked_atlas_attestation().as_ref()
                == Some(&(elements.clone(), instances.clone()))
            && draw.live_pass.as_ref().is_some_and(|live| {
                live_draw_matches(live, view, expected_pass, before, load, store)
            })
            && view.format() == wgpu::TextureFormat::Rgba8UnormSrgb)
            .then_some(draw)
    }

    /// An outer `None` means no raster pass or an out-of-range slot; an inner `None` is a hole.
    pub fn color_attachment(&self, slot: usize) -> Option<Option<ColorAttachment<'_>>> {
        Some(
            self.raster
                .as_ref()?
                .colors
                .get(slot)?
                .as_ref()
                .map(|color| {
                    (
                        &color.view,
                        color.before,
                        &color.load,
                        &color.store,
                        color.resolve.as_ref(),
                    )
                }),
        )
    }

    /// Outer `None` means no raster pass; inner `None` means no depth attachment.
    pub fn depth_attachment(&self) -> Option<Option<DepthAttachment<'_>>> {
        Some(self.raster.as_ref()?.depth.as_ref().map(|depth| {
            (
                &depth.view,
                depth.before,
                &depth.load,
                &depth.store,
                depth.read_only,
            )
        }))
    }

    pub fn writer_descriptors(&self) -> impl Iterator<Item = (&CheckedView, &'static str)> {
        self.raster.iter().flat_map(RasterSnapshot::writers)
    }
}

/// Consumed, ordered rows from one explicitly requested test-support trace.
pub struct NativeTrace {
    pub rows: Vec<NativeOperationRow>,
    pub complete: bool,
}

pub enum OriginalTraceError<E> {
    Body(E),
    Trace(ContractError),
}

struct Capture {
    encoder: usize,
    authority: SubmissionAuthority,
    publications: Publications,
    transaction_token: u64,
    active: Vec<Invocation>,
    rows: Vec<NativeOperationRow>,
    lifecycle: lifecycle::TraceState,
}

struct Invocation {
    id: u64,
    expected: usize,
    next: usize,
    draw_operation: Option<usize>,
    draws: Vec<(usize, NativeDrawCommand)>,
}

/// Non-Send arm handle. Dropping it without consuming a completed trace invalidates the capture.
pub struct NativeTraceScope {
    capture: Rc<RefCell<Capture>>,
    _not_send: PhantomData<Rc<()>>,
}

impl CompiledOperations {
    /// Arms a scoped trace around this packet's ordinary native encode.
    pub fn encode_with_trace(
        &self,
        registry: &super::ResourceRegistry,
        encoder: &mut wgpu::CommandEncoder,
        authority: &SubmissionAuthority,
        timer: Option<&mut crate::PassTimer>,
        draw: impl FnMut(super::RasterId, &mut wgpu::RenderPass<'_>),
    ) -> Result<NativeTrace, ContractError> {
        let scope = NativeTraceScope::arm(encoder, authority)?;
        let result = self.encode(registry, encoder, timer, draw);
        scope.finish(result)
    }

    /// Arms one checked native encode and preserves its original error precedence.
    pub fn encode_checked_with_trace(
        &self,
        registry: &super::ResourceRegistry,
        encoder: &mut wgpu::CommandEncoder,
        authority: &SubmissionAuthority,
        timer: Option<&mut crate::PassTimer>,
    ) -> Result<NativeTrace, ContractError> {
        let scope = NativeTraceScope::arm(encoder, authority)?;
        let result = self.encode_checked(registry, encoder, timer);
        scope.finish(result)
    }
}

pub fn with_original_trace<T, E>(
    encoder: &mut wgpu::CommandEncoder,
    publications: &Publications,
    authority: &SubmissionAuthority,
    packet_present: bool,
    body: impl FnOnce(&mut wgpu::CommandEncoder) -> Result<T, E>,
) -> Result<(T, NativeTrace), OriginalTraceError<E>> {
    let scope = NativeTraceScope::arm_original(encoder, publications, authority, packet_present)
        .map_err(OriginalTraceError::Trace)?;
    let result = body(encoder);
    let trace = scope.finish(Ok(()));
    match result {
        Err(error) => Err(OriginalTraceError::Body(error)),
        Ok(value) => trace
            .map(|trace| (value, trace))
            .map_err(OriginalTraceError::Trace),
    }
}

impl NativeTraceScope {
    fn arm(
        encoder: &wgpu::CommandEncoder,
        authority: &SubmissionAuthority,
    ) -> Result<Self, ContractError> {
        Self::arm_inner(encoder, None, authority, None)
    }

    fn arm_original(
        encoder: &wgpu::CommandEncoder,
        root: &Publications,
        authority: &SubmissionAuthority,
        packet_present: bool,
    ) -> Result<Self, ContractError> {
        Self::arm_inner(encoder, Some(root), authority, Some(packet_present))
    }

    fn arm_inner(
        encoder: &wgpu::CommandEncoder,
        root: Option<&Publications>,
        authority: &SubmissionAuthority,
        packet_present: Option<bool>,
    ) -> Result<Self, ContractError> {
        let nested = ACTIVE.with(|active| active.borrow().as_ref().map(Rc::clone));
        if let Some(capture) = nested {
            fault(&capture);
            return Err(foreign_encoder());
        }
        let publications =
            Publications::for_encoder(encoder).map_err(ContractError::Transaction)?;
        if publications.status() != TransactionStatus::Preparing
            || !publications.authority().same_authority(authority)
            || root.is_some_and(|root| !publications.same_transaction(root))
        {
            return Err(foreign_encoder());
        }
        let transaction_token = NEXT_CAPTURE.fetch_add(1, Ordering::Relaxed);
        let mut lifecycle = lifecycle::TraceState::new();
        if let Some(packet_present) = packet_present {
            lifecycle.expect_packet(packet_present);
        }
        if transaction_token == 0
            || !lifecycle.arm(std::ptr::from_ref(encoder).addr() as u64, transaction_token)
        {
            return Err(foreign_encoder());
        }
        let capture = Rc::new(RefCell::new(Capture {
            encoder: std::ptr::from_ref(encoder).addr(),
            authority: authority.clone(),
            publications,
            transaction_token,
            active: Vec::new(),
            rows: Vec::new(),
            lifecycle,
        }));
        let installed = ACTIVE.with(|active| {
            let mut active = active.borrow_mut();
            if active.is_some() {
                return false;
            }
            *active = Some(Rc::clone(&capture));
            true
        });
        if !installed {
            fault(&capture);
            return Err(foreign_encoder());
        }
        Ok(Self {
            capture,
            _not_send: PhantomData,
        })
    }

    fn finish(self, result: Result<(), ContractError>) -> Result<NativeTrace, ContractError> {
        let is_current = ACTIVE.with(|active| {
            active
                .borrow()
                .as_ref()
                .is_some_and(|current| Rc::ptr_eq(current, &self.capture))
        });
        let mut capture = self.capture.borrow_mut();
        if !is_current || result.is_err() || !capture.active.is_empty() {
            capture.lifecycle.refusal();
        }
        let complete =
            capture.lifecycle.accept() && capture.lifecycle.rows().len() == capture.rows.len();
        let rows = if complete {
            std::mem::take(&mut capture.rows)
        } else {
            capture.rows.clear();
            Vec::new()
        };
        drop(capture);
        ACTIVE.with(|active| {
            if active
                .borrow()
                .as_ref()
                .is_some_and(|current| Rc::ptr_eq(current, &self.capture))
            {
                active.borrow_mut().take();
            }
        });
        if result.is_ok() && !complete {
            return Err(foreign_encoder());
        }
        result.map(|()| NativeTrace { rows, complete })
    }
}

impl Drop for NativeTraceScope {
    fn drop(&mut self) {
        if Rc::strong_count(&self.capture) > 1 {
            fault(&self.capture);
            ACTIVE.with(|active| {
                if active
                    .borrow()
                    .as_ref()
                    .is_some_and(|current| Rc::ptr_eq(current, &self.capture))
                {
                    active.borrow_mut().take();
                }
            });
        }
    }
}

pub(super) struct InvocationGuard {
    capture: Rc<RefCell<Capture>>,
    id: lifecycle::Invocation,
    native_id: u64,
    finished: bool,
}

pub(super) fn begin(
    operations: &CompiledOperations,
    encoder: &wgpu::CommandEncoder,
) -> Option<InvocationGuard> {
    let capture = ACTIVE.with(|active| active.borrow().as_ref().map(Rc::clone))?;
    let current = Publications::for_encoder(encoder);
    let valid = current.as_ref().is_ok_and(|publications| {
        let state = capture.borrow();
        publications.status() == TransactionStatus::Preparing
            && publications.authority().same_authority(&state.authority)
            && publications.same_transaction(&state.publications)
            && std::ptr::from_ref(encoder).addr() == state.encoder
    });
    let native_id = NEXT_INVOCATION.fetch_add(1, Ordering::Relaxed);
    let id = lifecycle::Invocation(native_id);
    if native_id == 0 || !valid {
        fault(&capture);
        return Some(InvocationGuard {
            capture,
            id,
            native_id,
            finished: true,
        });
    }
    let mut state = capture.borrow_mut();
    let token = state.transaction_token;
    let root = state.encoder as u64;
    if state
        .lifecycle
        .begin(id, root, token, operations.operations.len())
        .is_err()
    {
        state.rows.clear();
        return Some(InvocationGuard {
            capture: Rc::clone(&capture),
            id,
            native_id,
            finished: true,
        });
    }
    state.active.push(Invocation {
        id: native_id,
        expected: operations.operations.len(),
        next: 0,
        draw_operation: None,
        draws: Vec::new(),
    });
    drop(state);
    Some(InvocationGuard {
        capture,
        id,
        native_id,
        finished: false,
    })
}

pub(super) fn before_operation(index: usize) {
    ACTIVE.with(|active| {
        let capture = active.borrow().as_ref().map(Rc::clone);
        let Some(capture) = capture else {
            return;
        };
        let mut state = capture.borrow_mut();
        let Some(invocation) = state.active.last_mut() else {
            state.lifecycle.refusal();
            state.rows.clear();
            return;
        };
        if invocation.draw_operation.replace(index).is_some() {
            state.lifecycle.refusal();
            state.rows.clear();
            return;
        }
        invocation.draws.clear();
    });
}

pub(super) fn record_draw(command: NativeDrawCommand) {
    ACTIVE.with(|active| {
        let capture = active.borrow().as_ref().map(Rc::clone);
        let Some(capture) = capture else {
            return;
        };
        let mut state = capture.borrow_mut();
        let Some(invocation) = state.active.last_mut() else {
            state.lifecycle.refusal();
            state.rows.clear();
            return;
        };
        let Some(index) = invocation.draw_operation else {
            state.lifecycle.refusal();
            state.rows.clear();
            return;
        };
        invocation.draws.push((index, command));
    });
}

pub(super) fn refusal() {
    ACTIVE.with(|active| {
        if let Some(capture) = active.borrow().as_ref() {
            fault(capture);
        }
    });
}

pub(super) fn checked_delegation() {
    ACTIVE.with(|active| {
        if let Some(capture) = active.borrow().as_ref() {
            let mut state = capture.borrow_mut();
            if !state.lifecycle.checked_delegation() {
                state.rows.clear();
            }
        }
    });
}

impl InvocationGuard {
    pub(super) fn begin_emission(
        &self,
        encoder: &wgpu::CommandEncoder,
    ) -> Option<Result<IncompleteEmission, RecorderError>> {
        let capture = self.capture.borrow();
        begin_active_emission(&capture.publications, encoder, EventTag::NativeOperation)
    }

    pub(super) fn commit_emission(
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

    pub(super) fn append(&mut self, append: &Append<'_>) {
        let Append {
            packet,
            operation,
            index,
            textures,
            buffers,
            staging,
            emission_token,
            encoder,
        } = *append;
        let mut state = self.capture.borrow_mut();
        let authenticated = Publications::for_encoder(encoder).is_ok_and(|root| {
            root.status() == TransactionStatus::Preparing
                && root.authority().same_authority(&state.authority)
                && root.same_transaction(&state.publications)
                && std::ptr::from_ref(encoder).addr() == state.encoder
        });
        if !authenticated {
            state.lifecycle.refusal();
            state.rows.clear();
            return;
        }
        let Some(active) = state.active.last_mut() else {
            state.lifecycle.refusal();
            state.rows.clear();
            return;
        };
        if active.id != self.native_id || index != active.next || index >= active.expected {
            state.lifecycle.refusal();
            state.rows.clear();
            return;
        }
        let Some(packet_operation) = packet.operations.get(index) else {
            state.lifecycle.refusal();
            state.rows.clear();
            return;
        };
        if !std::ptr::eq(operation, packet_operation) {
            state.lifecycle.refusal();
            state.rows.clear();
            return;
        }
        let draw_events = std::mem::take(&mut active.draws);
        let draw_operation = active.draw_operation.take();
        let Some(draws) = validate_draw_events(operation, index, draw_operation, draw_events)
        else {
            state.lifecycle.refusal();
            state.rows.clear();
            return;
        };
        let token = state.transaction_token;
        let root = state.encoder as u64;
        if state
            .lifecycle
            .append(self.id, root, token, index, index as u64)
            .is_err()
        {
            state.rows.clear();
            return;
        }
        let Some(active) = state.active.last_mut() else {
            state.lifecycle.refusal();
            state.rows.clear();
            return;
        };
        let Some(next) = active.next.checked_add(1) else {
            state.lifecycle.refusal();
            state.rows.clear();
            return;
        };
        active.next = next;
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

    pub(super) fn finish(mut self) {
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

type LiveRasterSnapshot = RasterSnapshot<RasterId, CheckedView, AttachmentLoad, wgpu::StoreOp>;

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

fn fault(capture: &Rc<RefCell<Capture>>) {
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

fn foreign_encoder() -> ContractError {
    ContractError::Transaction(worldrunner_render_gpu::submission::TransactionError::ForeignEncoder)
}

#[cfg(test)]
mod actual_descriptor_shape_tests {
    use super::super::{LiveAttachmentFeatures, LiveDrawFeatures, LiveDrawPass, RasterId};
    use super::{actual_descriptor_shape_matches, has_typed_color};
    use crate::StageId;

    fn actual() -> LiveDrawPass {
        LiveDrawPass {
            raster_id: RasterId::new(StageId::new("CPU descriptor stand-in", 0), 0),
            actual_color_count: 1,
            actual_slot0_occupied: true,
            colors: vec![None],
            features: LiveDrawFeatures {
                has_depth: false,
                has_timestamps: false,
                has_occlusion_query: false,
                has_multiview: false,
            },
            attachments: LiveAttachmentFeatures {
                has_resolve: false,
                has_depth_slice: false,
            },
            binding_count: 0,
        }
    }

    #[test]
    fn occupied_actual_slot_without_typed_color_is_not_qualifiable() {
        let color = super::super::LiveDrawColor {
            typed_view_identity: std::ptr::null(),
            descriptor_view_identity: std::ptr::null(),
            has_typed_color: false,
            allocation: None,
            range: None,
            typed_before: None,
            typed_load: None,
            typed_store: None,
            descriptor_load: wgpu::LoadOp::Load,
            descriptor_store: wgpu::StoreOp::Store,
            has_resolve: true,
            has_depth_slice: true,
        };
        assert!(!has_typed_color(&color));
        assert!(color.has_resolve);
        assert!(color.has_depth_slice);
    }

    #[test]
    fn rejects_extra_actual_attachment_with_one_typed_slot() {
        let mut facts = actual();
        facts.actual_color_count = 2;
        facts.colors.push(None);
        assert!(!actual_descriptor_shape_matches(&facts));
    }

    #[test]
    fn rejects_actual_empty_and_hole_at_slot_zero() {
        let mut empty = actual();
        empty.actual_color_count = 0;
        empty.actual_slot0_occupied = false;
        empty.colors.clear();
        assert!(!actual_descriptor_shape_matches(&empty));

        let mut hole = actual();
        hole.actual_slot0_occupied = false;
        hole.colors[0] = None;
        assert!(!actual_descriptor_shape_matches(&hole));
    }

    #[test]
    fn rejects_every_unexpected_actual_descriptor_feature() {
        for mutate in [
            |facts: &mut LiveDrawPass| facts.attachments.has_resolve = true,
            |facts: &mut LiveDrawPass| facts.attachments.has_depth_slice = true,
            |facts: &mut LiveDrawPass| facts.features.has_depth = true,
            |facts: &mut LiveDrawPass| facts.features.has_timestamps = true,
            |facts: &mut LiveDrawPass| facts.features.has_occlusion_query = true,
            |facts: &mut LiveDrawPass| facts.features.has_multiview = true,
        ] {
            let mut facts = actual();
            mutate(&mut facts);
            assert!(!actual_descriptor_shape_matches(&facts));
        }
    }
}
