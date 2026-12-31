mod evidence;

use std::{cell::Cell, time::Instant};

use worldrunner_render_gpu::submission::chronology::{self, RunError};
use worldrunner_render_gpu::submission::{PreparedFrame, Publications, SubmissionAuthority};
use worldrunner_render_post::{
    Readback, TerminalObservationResult, TerminalStagingClaim,
    contracts::{NativeOperationKind, NativeTrace, OriginalTraceError, with_original_trace},
};
use worldrunner_render_program::{
    offscreen::{
        AdmittedOffscreen, AdmittedRosterEntry, PendingOffscreen, PendingOffscreenIdentity,
    },
    runtime::ProgramArena,
};
use worldrunner_render_scene::compositor::{
    overlay_trace,
    paired_pre::{self, RecordedPre},
};

use super::{
    ExpectedPending, Renderer, Viewport,
    capture::{Encoding, Products},
    execution::OutputFrame,
    game_screen::ScreenRoute,
    paired_overlay_roles::{ExpectedRoute, OwnerSnapshot},
    readback::CAPTURE_READBACK_REQUEST_BYTES,
};
use crate::ViewerError;
use crate::retained::queued_offscreen::QueuedOffscreen;

const PRE_COPY_BYTE_CAP: u64 = 64 * 1024 * 1024;
const COMMAND_CHRONOLOGY_CAP: usize = 256;

enum OriginalPacket {
    Baseline,
    Producer {
        identity: PendingOffscreenIdentity,
        arena: ProgramArena,
    },
}

/// Independent inputs armed before redraw; never reconstructed from the host's pending packet.
pub(crate) struct OriginalGuard {
    packet: OriginalPacket,
    deadline: Instant,
    expected_view: worldrunner_render_scene::SceneView,
    layer_slot: usize,
    expected_route: ExpectedRoute,
    screen_route: ScreenRoute<wgpu::Texture>,
    authored_cohort: Option<(u64, u64)>,
}

impl OriginalGuard {
    pub(crate) fn new(
        deadline: Instant,
        producer: Option<(PendingOffscreenIdentity, ProgramArena)>,
        expected_view: &worldrunner_render_scene::SceneView,
        layer_slot: usize,
        expected_route: ExpectedRoute,
        screen_route: ScreenRoute<wgpu::Texture>,
        authored_cohort: Option<(u64, u64)>,
    ) -> Self {
        let packet = match producer {
            Some((identity, arena)) => OriginalPacket::Producer { identity, arena },
            None => OriginalPacket::Baseline,
        };
        Self {
            packet,
            deadline,
            expected_view: *expected_view,
            layer_slot,
            expected_route,
            screen_route,
            authored_cohort,
        }
    }

    pub(crate) fn expected_view(&self) -> &worldrunner_render_scene::SceneView {
        &self.expected_view
    }

    fn check_packet(
        &self,
        packet: Option<&QueuedOffscreen>,
        device: &wgpu::Device,
        authority: &SubmissionAuthority,
    ) -> Result<Option<&PendingOffscreenIdentity>, ViewerError> {
        let packet = packet.and_then(QueuedOffscreen::pending);
        match (&self.packet, packet) {
            (OriginalPacket::Baseline, None) => Ok(None),
            (OriginalPacket::Producer { identity, arena }, Some(packet))
                if identity.matches(packet, device, authority, arena) =>
            {
                if !packet.has_no_export_named(crate::game_screen::GAME_SCREEN.name) {
                    return Err(ViewerError::Driver(
                        "paired original packet exports GAME_SCREEN".into(),
                    ));
                }
                Ok(Some(identity))
            }
            _ => Err(ViewerError::Driver(
                "paired original pending packet mismatch".into(),
            )),
        }
    }

    pub(crate) fn check_deadline(&self) -> Result<(), ViewerError> {
        if Instant::now() >= self.deadline {
            return Err(ViewerError::Driver(
                "paired original deadline expired".into(),
            ));
        }
        Ok(())
    }
}

#[derive(Clone, Copy)]
struct PublishedCohortState {
    accepted: u64,
    ready: u64,
    published: u64,
    generation: u64,
    queue_empty: bool,
    world_view_matches: bool,
    capture_clean: bool,
}

fn authored_published_cohort_matches(state: PublishedCohortState) -> bool {
    state.accepted == state.generation
        && state.ready == state.generation
        && state.published == state.generation
        && state.generation == 2
        && state.queue_empty
        && state.world_view_matches
        && state.capture_clean
}

#[cfg(test)]
mod authored_cohort_predicate_tests {
    use super::{PublishedCohortState, authored_published_cohort_matches};

    #[test]
    fn exact_published_authored_cohort_is_a_true_positive_and_rejects_each_divergence() {
        let exact = PublishedCohortState {
            accepted: 2,
            ready: 2,
            published: 2,
            generation: 2,
            queue_empty: true,
            world_view_matches: true,
            capture_clean: true,
        };
        assert!(authored_published_cohort_matches(exact));
        let wrong = [
            (1, 2, 2, 2, true, true, true),
            (2, 1, 2, 2, true, true, true),
            (2, 2, 1, 2, true, true, true),
            (2, 2, 2, 1, true, true, true),
            (2, 2, 2, 2, false, true, true),
            (2, 2, 2, 2, true, false, true),
            (2, 2, 2, 2, true, true, false),
        ];
        assert!(wrong.into_iter().all(|state| {
            !authored_published_cohort_matches(PublishedCohortState {
                accepted: state.0,
                ready: state.1,
                published: state.2,
                generation: state.3,
                queue_empty: state.4,
                world_view_matches: state.5,
                capture_clean: state.6,
            })
        }));
    }
}

/// A delivery lock can identify the capture, but only the armed Session can supply this guard.
pub(crate) trait GuardedCapture {
    fn expectation(&self) -> &ExpectedPending;
    fn original(&self) -> Option<&OriginalGuard>;
}

impl GuardedCapture for ExpectedPending {
    fn expectation(&self) -> &ExpectedPending {
        self
    }

    fn original(&self) -> Option<&OriginalGuard> {
        None
    }
}

impl GuardedCapture for (&ExpectedPending, &OriginalGuard) {
    fn expectation(&self) -> &ExpectedPending {
        self.0
    }

    fn original(&self) -> Option<&OriginalGuard> {
        Some(self.1)
    }
}

impl std::ops::Deref for dyn GuardedCapture + '_ {
    type Target = ExpectedPending;

    fn deref(&self) -> &Self::Target {
        self.expectation()
    }
}

enum AdmissionState {
    Waiting,
    Observed(Vec<AdmittedRosterEntry>),
    Rejected,
}

pub(super) struct OriginalAdmission<'a> {
    identity: &'a PendingOffscreenIdentity,
    state: Cell<AdmissionState>,
}

impl<'a> OriginalAdmission<'a> {
    pub(super) fn new(identity: &'a PendingOffscreenIdentity) -> Self {
        Self {
            identity,
            state: Cell::new(AdmissionState::Waiting),
        }
    }

    pub(super) fn observe(&self, admitted: &AdmittedOffscreen) -> Result<(), ViewerError> {
        if !matches!(
            self.state.replace(AdmissionState::Rejected),
            AdmissionState::Waiting
        ) {
            return Err(native_roster_error());
        }
        let roster = self
            .identity
            .admitted_roster_join(admitted)
            .map_err(|fault| {
                ViewerError::Driver(format!("paired original offscreen roster: {fault:?}"))
            })?;
        self.state.set(AdmissionState::Observed(roster));
        Ok(())
    }
}

pub(super) struct OriginalNative {
    trace: NativeTrace,
    roster: Vec<AdmittedRosterEntry>,
}

impl OriginalNative {
    pub(super) fn join(
        trace: NativeTrace,
        admission: Option<OriginalAdmission<'_>>,
    ) -> Result<Self, ViewerError> {
        if !trace.complete {
            return Err(native_roster_error());
        }
        let roster = if let Some(admission) = admission {
            let AdmissionState::Observed(roster) = admission.state.into_inner() else {
                return Err(native_roster_error());
            };
            let first = trace.rows.first().ok_or_else(native_roster_error)?;
            let matches = roster.len() == trace.rows.len()
                && roster
                    .iter()
                    .zip(&trace.rows)
                    .enumerate()
                    .all(|(index, (entry, row))| {
                        entry.original_index == index
                            && row.ordinal == index
                            && row.invocation == first.invocation
                            && entry.id == row.raster_id()
                            && entry.readback_order.is_some()
                                == (row.kind == NativeOperationKind::ReadbackTexture)
                            && row.kind != NativeOperationKind::ReadbackBuffer
                    });
            if !matches {
                return Err(native_roster_error());
            }
            roster
        } else if trace.rows.is_empty() {
            Vec::new()
        } else {
            return Err(native_roster_error());
        };
        Ok(Self { trace, roster })
    }
}

/// Renders the game screen, under the original trace joined to the admission when a paired
/// claim is active.
pub(super) fn render_screen<'a>(
    claim: Option<Claim<'_>>,
    encoder: &mut wgpu::CommandEncoder,
    publications: &Publications,
    authority: &SubmissionAuthority,
    admission: Option<OriginalAdmission<'a>>,
    render: impl FnOnce(
        &mut wgpu::CommandEncoder,
        Option<&OriginalAdmission<'a>>,
    ) -> Result<(), ViewerError>,
) -> Result<Option<OriginalNative>, ViewerError> {
    if claim.is_none() {
        render(encoder, admission.as_ref())?;
        return Ok(None);
    }
    let ((), trace) = with_original_trace(
        encoder,
        publications,
        authority,
        admission.is_some(),
        |encoder| render(encoder, admission.as_ref()),
    )
    .map_err(original_trace_error)?;
    OriginalNative::join(trace, admission).map(Some)
}

fn native_roster_error() -> ViewerError {
    ViewerError::Driver("paired original roster does not match the native invocation".into())
}

pub(super) struct PresentationObservation {
    pre: RecordedPre,
    overlay: overlay_trace::Trace,
    native: OriginalNative,
    owner: Option<OwnerSnapshot>,
}

pub(super) type Recorded = evidence::Evidence<PresentationObservation, TerminalObservationResult>;

pub(super) struct Request<'a> {
    pub claim: Claim<'a>,
    pub identity: Option<&'a PendingOffscreenIdentity>,
    pub owner_layer_slot: usize,
    pub screen_route: &'a ScreenRoute<wgpu::Texture>,
    deadline: Instant,
    pub evidence: &'a mut Option<Recorded>,
}

pub(super) struct RouteParts<'a> {
    pub claim: Option<Claim<'a>>,
    pub admission: Option<OriginalAdmission<'a>>,
    pub screen_route: Option<&'a ScreenRoute<wgpu::Texture>>,
    pub owner_layer_slot: Option<usize>,
}

pub(super) fn route_parts<'data>(request: Option<&Request<'data>>) -> RouteParts<'data> {
    request.map_or(
        RouteParts {
            claim: None,
            admission: None,
            screen_route: None,
            owner_layer_slot: None,
        },
        |request| RouteParts {
            claim: Some(request.claim),
            admission: request.identity.map(OriginalAdmission::new),
            screen_route: Some(request.screen_route),
            owner_layer_slot: Some(request.owner_layer_slot),
        },
    )
}

pub(super) struct PreTake<'a> {
    backing: &'a wgpu::Texture,
    output: &'a wgpu::TextureView,
    terminal_staging: TerminalStagingClaim,
    size: [u32; 2],
    identity: Option<&'a PendingOffscreenIdentity>,
    deadline: Instant,
    original: &'a OriginalGuard,
    screen_route: &'a ScreenRoute<wgpu::Texture>,
    offered_layers: Option<wgpu::Texture>,
}

impl PreTake<'_> {
    pub(super) fn validate_roles(&self, recorded: &Recorded) -> Result<(), ViewerError> {
        let owner = recorded.pre.owner.as_ref().ok_or_else(|| {
            ViewerError::Driver("paired staged overlay owner snapshot missing".into())
        })?;
        owner
            .validate(
                &recorded.pre.overlay,
                self.original.layer_slot,
                &self.original.expected_route,
                self.offered_layers.as_ref(),
                self.output,
            )
            .map_err(|reason| {
                ViewerError::Driver(format!("paired original overlay role refusal: {reason:?}"))
            })
    }

    pub(super) fn request<'a>(&'a self, evidence: &'a mut Option<Recorded>) -> Request<'a> {
        Request {
            claim: Claim {
                backing: self.backing,
                original_output: self.output,
                terminal_staging: &self.terminal_staging,
                size: self.size,
            },
            identity: self.identity,
            owner_layer_slot: self.original.layer_slot,
            screen_route: self.screen_route,
            deadline: self.deadline,
            evidence,
        }
    }
}

impl Renderer {
    pub(super) fn pre_take<'a>(
        &self,
        frame: &'a OutputFrame,
        output: &'a wgpu::TextureView,
        host: Option<&crate::RenderHost>,
        selected: Option<&(u64, Products)>,
        guarded: &'a dyn GuardedCapture,
    ) -> Result<PreTake<'a>, ViewerError> {
        let expected = guarded.expectation();
        let original = guarded_original(guarded)?;
        original.check_deadline()?;
        if self.resident.depth_fitting_enabled() {
            return Err(ViewerError::UnsupportedScene(
                "paired finish with depth fitting",
            ));
        }
        let host = host.ok_or_else(|| ViewerError::Driver("paired frame has no host".into()))?;
        original
            .screen_route
            .validate_offer(host.game_screen.as_ref())?;
        let identity = original.check_packet(
            host.offscreen.as_ref(),
            self.context.device(),
            self.context.submission(),
        )?;
        validate_authored_cohort(original, host)?;
        if !paired_host_capture_matches(
            expected,
            selected,
            host,
            self.streaming.captures.is_pending(),
        ) {
            return Err(ViewerError::Driver("paired host capture refusal".into()));
        }
        let (_, products) =
            selected.ok_or_else(|| ViewerError::Driver("paired display missing".into()))?;
        let [width, height] = self
            .presentation
            .scheduler
            .configuration()
            .frame
            .output_extent();
        let backing = &frame.texture;
        let terminal_staging = prepare_paired_display(
            products,
            super::capture::OrdinaryBacking {
                texture: backing,
                render_extent: Viewport { width, height },
                owned_by_execution: self.execution.owns_offscreen_texture(backing),
                presents: frame.presents,
            },
            output,
            super::capture::DisplayRoute {
                extent: expected.viewport,
                format: crate::presentation::COLOR,
            },
        )?;
        Ok(make_pre_take(
            backing,
            output,
            terminal_staging,
            PreTakeContext {
                expected,
                identity,
                original,
                offered_layers: host.ui_layers.clone(),
            },
        ))
    }
}

struct PreTakeContext<'a> {
    expected: &'a ExpectedPending,
    identity: Option<&'a PendingOffscreenIdentity>,
    original: &'a OriginalGuard,
    offered_layers: Option<wgpu::Texture>,
}

fn make_pre_take<'a>(
    backing: &'a wgpu::Texture,
    output: &'a wgpu::TextureView,
    terminal_staging: TerminalStagingClaim,
    context: PreTakeContext<'a>,
) -> PreTake<'a> {
    PreTake {
        backing,
        output,
        terminal_staging,
        size: [
            context.expected.viewport.width,
            context.expected.viewport.height,
        ],
        identity: context.identity,
        deadline: context.original.deadline,
        original: context.original,
        screen_route: &context.original.screen_route,
        offered_layers: context.offered_layers,
    }
}

fn prepare_paired_display(
    products: &Products,
    backing: super::capture::OrdinaryBacking<'_>,
    output: &wgpu::TextureView,
    route: super::capture::DisplayRoute,
) -> Result<TerminalStagingClaim, ViewerError> {
    products
        .pre_take_display(backing, output, route)
        .map_err(|reason| ViewerError::Driver(format!("paired ordinary display: {reason:?}")))
}

fn guarded_original(guarded: &dyn GuardedCapture) -> Result<&OriginalGuard, ViewerError> {
    guarded.original().ok_or_else(|| {
        ViewerError::Driver("paired delivery lock has no original preparation guard".into())
    })
}

fn paired_host_capture_matches(
    expected: &ExpectedPending,
    selected: Option<&(u64, Products)>,
    host: &crate::RenderHost,
    streaming_capture_pending: bool,
) -> bool {
    super::paired_pre_take_matches(
        (expected.id, expected.generation),
        selected.map(|(id, _)| *id),
        host.captures
            .paired_plain_waiting(expected.id, expected.generation),
        streaming_capture_pending,
    )
}

fn validate_authored_cohort(
    original: &OriginalGuard,
    host: &crate::RenderHost,
) -> Result<(), ViewerError> {
    if let Some((capture_id, generation)) = original.authored_cohort {
        let readiness = &host.readiness;
        if !authored_published_cohort_matches(PublishedCohortState {
            accepted: readiness.accepted,
            ready: readiness.ready,
            published: readiness.published,
            generation,
            queue_empty: readiness.queue.is_empty(),
            world_view_matches: readiness.world_view == Some(original.expected_view),
            capture_clean: host.captures.paired_plain_waiting(capture_id, generation),
        }) {
            return Err(ViewerError::Driver(
                "paired authored baseline cohort refusal".into(),
            ));
        }
    }
    Ok(())
}

#[derive(Clone, Copy)]
pub(super) struct Claim<'a> {
    backing: &'a wgpu::Texture,
    original_output: &'a wgpu::TextureView,
    terminal_staging: &'a TerminalStagingClaim,
    size: [u32; 2],
}

fn original_trace_error(error: OriginalTraceError<ViewerError>) -> ViewerError {
    match error {
        OriginalTraceError::Body(error) => error,
        OriginalTraceError::Trace(error) => {
            ViewerError::Driver(format!("paired original trace: {error}"))
        }
    }
}

/// A checked finish authenticates preparation only. Until the atlas and role join and `PairedMaps`
/// handoff exist, abandon the original prepared frame before it can submit or publish capture.
pub(super) fn refuse_unverified(recorded: Recorded) -> ViewerError {
    let PresentationObservation {
        pre,
        overlay,
        native,
        owner,
    } = recorded.pre;
    let OriginalNative { trace, roster } = native;
    drop((pre, overlay, trace, roster, owner, recorded.terminal));
    ViewerError::Driver(
        "paired submit refused: atlas and role verification and PairedMaps handoff required".into(),
    )
}

struct PresentationActors {
    native: OriginalNative,
    owner: Option<OwnerSnapshot>,
}

impl Claim<'_> {
    pub(super) fn encode_output(
        self,
        (encoder, root): (&mut wgpu::CommandEncoder, &Publications),
        output: &wgpu::TextureView,
        mut selected: Option<&mut Products>,
        native: Option<OriginalNative>,
        owner: Option<OwnerSnapshot>,
        capture: &Encoding<'_>,
    ) -> Result<Recorded, ViewerError> {
        let native = native.ok_or_else(|| {
            ViewerError::Driver("paired original trace missing before presentation".into())
        })?;
        if self.original_output != output {
            return Err(ViewerError::Driver(
                "paired original output view mismatch".into(),
            ));
        }
        let pre = self.record_present(
            capture.device,
            root,
            output,
            PresentationActors { native, owner },
            || capture.presentation.present(encoder, output),
        )?;
        let terminal = self.arm_terminal(capture.device, root, selected.as_deref(), pre)?;
        capture.encode(encoder, output, selected.as_deref_mut(), false)?;
        terminal(selected.as_deref())
    }

    fn record_present(
        self,
        device: &wgpu::Device,
        root: &Publications,
        output: &wgpu::TextureView,
        actors: PresentationActors,
        present: impl FnOnce() -> Result<(), ViewerError>,
    ) -> Result<PresentationObservation, ViewerError> {
        let (((), overlay), pre) = paired_pre::record(
            &paired_pre::Expected {
                device,
                root,
                output,
                backing: self.backing,
                size: self.size,
                byte_cap: PRE_COPY_BYTE_CAP,
            },
            || overlay_trace::record(root, output, present),
        )?;
        Ok(PresentationObservation {
            pre,
            overlay,
            native: actors.native,
            owner: actors.owner,
        })
    }

    fn arm_terminal(
        self,
        device: &wgpu::Device,
        root: &Publications,
        selected: Option<&Products>,
        pre: PresentationObservation,
    ) -> Result<impl FnOnce(Option<&Products>) -> Result<Recorded, ViewerError> + use<>, ViewerError>
    {
        let terminal = terminal_readback(selected)?
            .arm_terminal_observation(
                self.terminal_staging,
                self.backing,
                self.size,
                CAPTURE_READBACK_REQUEST_BYTES,
                device.limits().max_buffer_size,
                root,
            )
            .map_err(|fault| ViewerError::Driver(format!("paired terminal arm: {fault:?}")))?;

        // The guard owns its claim; it carries no readback borrow across capture encoding.
        Ok(move |selected: Option<&Products>| {
            let terminal = terminal_readback(selected)?
                .finish_terminal_observation(terminal)
                .map_err(|fault| {
                    ViewerError::Driver(format!("paired terminal finish: {fault:?}"))
                })?;
            Recorded::join(
                pre,
                terminal,
                |pre| pre.pre.staging.resource(),
                |terminal| terminal.buffer().clone(),
            )
            .ok_or_else(|| ViewerError::Driver("paired copies share staging".into()))
        })
    }
}

fn terminal_readback(selected: Option<&Products>) -> Result<&Readback, ViewerError> {
    selected
        .ok_or_else(|| ViewerError::Driver("paired preparation has no selected Products".into()))?
        .paired_display_readback()
        .map_err(|reason| ViewerError::Driver(format!("paired terminal display: {reason:?}")))
}

pub(super) fn checked_prepare(
    device: &wgpu::Device,
    authority: &SubmissionAuthority,
    request: &mut Request<'_>,
    provisional: &Cell<Option<Recorded>>,
    encode: impl FnOnce(&mut wgpu::CommandEncoder, &mut Publications) -> Result<(), ViewerError>,
) -> Result<PreparedFrame, ViewerError> {
    if request.evidence.is_some() {
        return Err(ViewerError::Driver(
            "paired preparation evidence slot is occupied".into(),
        ));
    }
    let prepared = super::paired_finish::checked_prepare(
        device,
        authority,
        request.deadline,
        |encoder, root| {
            // Native work, the overlay witness and both display copies share this recorder.
            let recorded = chronology::record(
                &root.clone(),
                encoder,
                COMMAND_CHRONOLOGY_CAP,
                |encoder, _| encode(encoder, root),
            );
            match recorded {
                Ok(((), events)) => events.map(|_| ()),
                Err(RunError::Start(error)) => Err(error),
                Err(RunError::Body(error)) => return Err(error),
            }
            .map_err(|error| ViewerError::Driver(format!("paired command chronology: {error:?}")))
        },
    );
    evidence::finish(
        prepared,
        provisional.take(),
        request.evidence,
        ViewerError::Driver("paired preparation evidence missing after checked finish".into()),
    )
}
