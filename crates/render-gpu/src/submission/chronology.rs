//! Test-support command chronology bound to one live prepared frame.
use super::{Publications, TransactionStatus, encoder_identity};
use std::cell::{Cell, RefCell};
use std::sync::atomic::{AtomicU64, Ordering};

static NEXT_SCOPE: AtomicU64 = AtomicU64::new(1);
static NEXT_EMISSION: AtomicU64 = AtomicU64::new(1);
const MAX_EVENTS: usize = 256;
struct ActiveState {
    publications: Publications,
    encoder: u64,
    scope: u64,
    limit: usize,
    failure: std::rc::Rc<Cell<Option<RecorderError>>>,
    shared_events: std::rc::Rc<RefCell<Vec<Event>>>,
    pending_emissions: std::rc::Rc<Cell<usize>>,
}

struct ActiveScope {
    scope: u64,
    encoder: u64,
    state: std::rc::Rc<ActiveState>,
}

thread_local! {
    static ACTIVE_SCOPE: RefCell<Option<ActiveScope>> = const { RefCell::new(None) };
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EventTag {
    NativeOperation,
    PreCopy,
    OverlayDraw,
    TerminalCopy,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct EmissionToken(u64);

impl EmissionToken {
    pub fn get(self) -> u64 {
        self.0
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RecorderError {
    Nested,
    ForeignTransaction,
    ForeignEncoder,
    WrongPhase,
    Overflow,
    Closed,
    TokenExhausted,
    ProducerUnwind,
    IncompleteEmission,
    MissingDraw,
}

#[derive(Debug, PartialEq, Eq)]
pub enum RunError<E> {
    Body(E),
    Start(RecorderError),
}

type RecordResult<T, E> = Result<(T, Result<Vec<Event>, RecorderError>), RunError<E>>;

#[derive(Debug, PartialEq, Eq)]
pub struct Event {
    pub token: EmissionToken,
    pub tag: EventTag,
}

struct ScopeGuard {
    scope: u64,
    failure: std::rc::Rc<std::cell::Cell<Option<RecorderError>>>,
}

impl Drop for ScopeGuard {
    fn drop(&mut self) {
        if std::thread::panicking() && self.failure.get().is_none() {
            self.failure.set(Some(RecorderError::ProducerUnwind));
        }
        ACTIVE_SCOPE.with(|active| {
            let mut active = active.borrow_mut();
            if active
                .as_ref()
                .is_some_and(|scope| scope.scope == self.scope)
            {
                *active = None;
            }
        });
    }
}

/// Opaque pass capability minted only by a recorder bound to its active frame.
#[derive(Clone, Copy, Debug)]
pub struct PassBinding {
    scope: u64,
    encoder: u64,
}

/// Opaque in-progress overlay pass. Each indexed draw appends its token while the pass is live;
/// commit reauthenticates the original encoder after the render pass has been dropped.
#[must_use = "commit the overlay pass after encoding, or let it fail the recorder"]
pub struct ActiveOverlayPass {
    publications: Publications,
    encoder: u64,
    scope: u64,
    limit: usize,
    events: std::rc::Rc<RefCell<Vec<Event>>>,
    failure: std::rc::Rc<Cell<Option<RecorderError>>>,
    pending: std::rc::Rc<Cell<usize>>,
    draws: usize,
    committed: bool,
}

impl ActiveOverlayPass {
    /// Append one distinct token for the original indexed draw that just encoded.
    pub fn draw_token(&mut self) -> Result<EmissionToken, RecorderError> {
        authenticate_bound(&self.publications, self.encoder, self.scope, &self.failure)?;
        let token = push_shared(
            &self.events,
            self.limit,
            &self.failure,
            EventTag::OverlayDraw,
        )?;
        self.draws += 1;
        Ok(token)
    }

    /// Reauthenticate the original Preparing root and encoder after dropping the render pass.
    pub fn commit(
        mut self,
        publications: &Publications,
        encoder: &wgpu::CommandEncoder,
    ) -> Result<(), RecorderError> {
        let result = authenticate_context(
            publications,
            &self.publications,
            encoder,
            self.scope,
            self.encoder,
            &self.failure,
        )
        .and_then(|()| {
            if self.draws == 0 {
                fail(&self.failure, RecorderError::MissingDraw)
            } else {
                Ok(())
            }
        });
        self.finish();
        result
    }

    fn finish(&mut self) {
        self.committed = true;
        self.pending.set(self.pending.get().saturating_sub(1));
    }
}

impl Drop for ActiveOverlayPass {
    fn drop(&mut self) {
        if !self.committed {
            self.pending.set(self.pending.get().saturating_sub(1));
            if self.failure.get().is_none() {
                self.failure.set(Some(RecorderError::IncompleteEmission));
            }
        }
    }
}

/// Mutable writer confined to the lexical body that authenticated its frame.
pub struct Recorder {
    publications: Publications,
    encoder: u64,
    scope: u64,
    limit: usize,
    failure: std::rc::Rc<Cell<Option<RecorderError>>>,
    shared_events: std::rc::Rc<RefCell<Vec<Event>>>,
    pending_emissions: std::rc::Rc<Cell<usize>>,
}

impl Recorder {
    /// Begin an optional command emission that commits only after encoding succeeds.
    pub fn begin_incomplete_emission(
        &mut self,
        publications: &Publications,
        encoder: &wgpu::CommandEncoder,
        tag: EventTag,
    ) -> Result<IncompleteEmission, RecorderError> {
        self.authenticate(publications, encoder)?;
        let pending = self.pending_emissions.get();
        if pending >= MAX_EVENTS {
            return self.reject(RecorderError::Overflow);
        }
        self.pending_emissions.set(pending + 1);
        Ok(IncompleteEmission {
            publications: self.publications.clone(),
            encoder: self.encoder,
            scope: self.scope,
            tag,
            limit: self.limit,
            events: std::rc::Rc::clone(&self.shared_events),
            failure: std::rc::Rc::clone(&self.failure),
            pending: std::rc::Rc::clone(&self.pending_emissions),
            committed: false,
        })
    }

    /// Bind a pass to this frame after confirming its actual encoder and Preparing transaction.
    pub fn bind_pass(
        &mut self,
        publications: &Publications,
        encoder: &wgpu::CommandEncoder,
    ) -> Result<PassBinding, RecorderError> {
        self.authenticate(publications, encoder)?;
        Ok(PassBinding {
            scope: self.scope,
            encoder: encoder_identity(encoder),
        })
    }

    /// Append a raw event from this exact encoder. Tokens are unique process-wide.
    pub fn append(
        &mut self,
        publications: &Publications,
        encoder: &wgpu::CommandEncoder,
        tag: EventTag,
    ) -> Result<EmissionToken, RecorderError> {
        self.authenticate(publications, encoder)?;
        self.push(tag)
    }

    /// Append a pass event using an opaque binding minted by `bind_pass` in this scope.
    pub fn append_pass(
        &mut self,
        publications: &Publications,
        encoder: &wgpu::CommandEncoder,
        binding: PassBinding,
        tag: EventTag,
    ) -> Result<EmissionToken, RecorderError> {
        self.authenticate(publications, encoder)?;
        if binding.scope != self.scope || binding.encoder != self.encoder {
            return self.reject(RecorderError::ForeignEncoder);
        }
        self.push(tag)
    }

    fn authenticate(
        &mut self,
        publications: &Publications,
        encoder: &wgpu::CommandEncoder,
    ) -> Result<(), RecorderError> {
        authenticate_context(
            publications,
            &self.publications,
            encoder,
            self.scope,
            self.encoder,
            &self.failure,
        )
    }

    fn push(&mut self, tag: EventTag) -> Result<EmissionToken, RecorderError> {
        push_shared(&self.shared_events, self.limit, &self.failure, tag)
    }

    fn reject<T>(&mut self, error: RecorderError) -> Result<T, RecorderError> {
        if self.failure.get().is_none() {
            self.failure.set(Some(error));
        }
        Err(error)
    }
}

/// Begin an optional emission through the actual encoder's active recording scope.
/// Returns `None` without examining the root or encoder when no recorder is active.
pub fn begin_active_emission(
    publications: &Publications,
    encoder: &wgpu::CommandEncoder,
    tag: EventTag,
) -> Option<Result<IncompleteEmission, RecorderError>> {
    active_state().map(|state| state.begin(publications, encoder, tag))
}

/// Begin a fallible overlay pass without retaining a borrow of the encoder.
/// Commit the returned capability only after all pass commands have encoded.
pub fn begin_active_overlay_pass(
    publications: &Publications,
    encoder: &wgpu::CommandEncoder,
) -> Option<Result<ActiveOverlayPass, RecorderError>> {
    active_state().map(|state| {
        authenticate_context(
            publications,
            &state.publications,
            encoder,
            state.scope,
            state.encoder,
            &state.failure,
        )?;
        let pending = state.pending_emissions.get();
        if pending >= MAX_EVENTS {
            return fail(&state.failure, RecorderError::Overflow);
        }
        state.pending_emissions.set(pending + 1);
        Ok(ActiveOverlayPass {
            publications: state.publications.clone(),
            encoder: state.encoder,
            scope: state.scope,
            limit: state.limit,
            events: std::rc::Rc::clone(&state.shared_events),
            failure: std::rc::Rc::clone(&state.failure),
            pending: std::rc::Rc::clone(&state.pending_emissions),
            draws: 0,
            committed: false,
        })
    })
}

fn authenticate_bound(
    publications: &Publications,
    encoder: u64,
    scope: u64,
    failure: &Cell<Option<RecorderError>>,
) -> Result<(), RecorderError> {
    if let Some(error) = failure.get() {
        return Err(error);
    }
    if publications.status() != TransactionStatus::Preparing {
        return fail(failure, RecorderError::WrongPhase);
    }
    let active = ACTIVE_SCOPE.with(|active| {
        active.borrow().as_ref().is_some_and(|active_scope| {
            active_scope.scope == scope
                && active_scope.encoder == encoder
                && std::ptr::eq(std::rc::Rc::as_ptr(&active_scope.state.failure), failure)
        })
    });
    if !active {
        return fail(failure, RecorderError::Closed);
    }
    Ok(())
}

fn active_state() -> Option<std::rc::Rc<ActiveState>> {
    ACTIVE_SCOPE.with(|active| {
        active
            .borrow()
            .as_ref()
            .map(|scope| std::rc::Rc::clone(&scope.state))
    })
}

impl ActiveState {
    fn begin(
        &self,
        publications: &Publications,
        encoder: &wgpu::CommandEncoder,
        tag: EventTag,
    ) -> Result<IncompleteEmission, RecorderError> {
        authenticate_context(
            publications,
            &self.publications,
            encoder,
            self.scope,
            self.encoder,
            &self.failure,
        )?;
        let pending = self.pending_emissions.get();
        if pending >= MAX_EVENTS {
            return fail(&self.failure, RecorderError::Overflow);
        }
        self.pending_emissions.set(pending + 1);
        Ok(IncompleteEmission {
            publications: self.publications.clone(),
            encoder: self.encoder,
            scope: self.scope,
            tag,
            limit: self.limit,
            events: std::rc::Rc::clone(&self.shared_events),
            failure: std::rc::Rc::clone(&self.failure),
            pending: std::rc::Rc::clone(&self.pending_emissions),
            committed: false,
        })
    }
}

/// Opaque, single-use capability for one command emission within an active recorder.
#[must_use = "commit the emission after encoding, or let it fail the recorder"]
pub struct IncompleteEmission {
    publications: Publications,
    encoder: u64,
    scope: u64,
    tag: EventTag,
    limit: usize,
    events: std::rc::Rc<RefCell<Vec<Event>>>,
    failure: std::rc::Rc<Cell<Option<RecorderError>>>,
    pending: std::rc::Rc<Cell<usize>>,
    committed: bool,
}

impl IncompleteEmission {
    /// Reauthenticate the original Preparing root and actual encoder, then append one event.
    pub fn commit(
        mut self,
        publications: &Publications,
        encoder: &wgpu::CommandEncoder,
    ) -> Result<EmissionToken, RecorderError> {
        let result = authenticate_context(
            publications,
            &self.publications,
            encoder,
            self.scope,
            self.encoder,
            &self.failure,
        )
        .and_then(|()| push_shared(&self.events, self.limit, &self.failure, self.tag));
        self.finish();
        result
    }

    fn finish(&mut self) {
        self.committed = true;
        self.pending.set(self.pending.get().saturating_sub(1));
    }
}

impl Drop for IncompleteEmission {
    fn drop(&mut self) {
        if !self.committed {
            self.pending.set(self.pending.get().saturating_sub(1));
            if self.failure.get().is_none() {
                self.failure.set(Some(RecorderError::IncompleteEmission));
            }
        }
    }
}

fn authenticate_context(
    publications: &Publications,
    expected: &Publications,
    encoder: &wgpu::CommandEncoder,
    scope: u64,
    encoder_id: u64,
    failure: &Cell<Option<RecorderError>>,
) -> Result<(), RecorderError> {
    if let Some(error) = failure.get() {
        return Err(error);
    }
    let active = ACTIVE_SCOPE.with(|active| {
        let active = active.borrow();
        active.as_ref().is_some_and(|active_scope| {
            active_scope.scope == scope
                && active_scope.encoder == encoder_id
                && std::ptr::eq(std::rc::Rc::as_ptr(&active_scope.state.failure), failure)
        })
    });
    if !active {
        return fail(failure, RecorderError::Closed);
    }
    if publications.status() != TransactionStatus::Preparing
        || expected.status() != TransactionStatus::Preparing
    {
        return fail(failure, RecorderError::WrongPhase);
    }
    if !publications.same_transaction(expected)
        || !publications
            .authority()
            .same_authority(expected.authority())
    {
        return fail(failure, RecorderError::ForeignTransaction);
    }
    if encoder_identity(encoder) != encoder_id {
        return fail(failure, RecorderError::ForeignEncoder);
    }
    match Publications::for_encoder(encoder) {
        Ok(current)
            if current.same_transaction(expected)
                && current.authority().same_authority(expected.authority()) =>
        {
            Ok(())
        }
        _ => fail(failure, RecorderError::ForeignTransaction),
    }
}

fn push_shared(
    events: &RefCell<Vec<Event>>,
    limit: usize,
    failure: &Cell<Option<RecorderError>>,
    tag: EventTag,
) -> Result<EmissionToken, RecorderError> {
    let mut events = events.borrow_mut();
    if events.len() >= limit {
        return fail(failure, RecorderError::Overflow);
    }
    match NEXT_EMISSION.try_update(Ordering::Relaxed, Ordering::Relaxed, |value| {
        value.checked_add(1)
    }) {
        Ok(token) => {
            let token = EmissionToken(token);
            events.push(Event { token, tag });
            Ok(token)
        }
        Err(_) => fail(failure, RecorderError::TokenExhausted),
    }
}

fn fail<T>(
    failure: &Cell<Option<RecorderError>>,
    error: RecorderError,
) -> Result<T, RecorderError> {
    if failure.get().is_none() {
        failure.set(Some(error));
    }
    Err(error)
}

fn reject_nested_scope() -> bool {
    ACTIVE_SCOPE.with(|active| {
        let active = active.borrow();
        if let Some(outer_scope) = active.as_ref() {
            let outer_failure = &outer_scope.state.failure;
            if outer_failure.get().is_none() {
                outer_failure.set(Some(RecorderError::Nested));
            }
            true
        } else {
            false
        }
    })
}

fn check_transaction(
    publications: &Publications,
    encoder: &wgpu::CommandEncoder,
) -> Result<u64, RecorderError> {
    if publications.status() != TransactionStatus::Preparing {
        return Err(RecorderError::WrongPhase);
    }
    let encoder_id = encoder_identity(encoder);
    let current = Publications::for_encoder(encoder).map_err(|_| RecorderError::ForeignEncoder)?;
    if !current.same_transaction(publications)
        || !current.authority().same_authority(publications.authority())
    {
        return Err(RecorderError::ForeignTransaction);
    }
    Ok(encoder_id)
}

fn close_recorder(
    recorder: &mut Recorder,
    publications: &Publications,
    encoder: &wgpu::CommandEncoder,
) -> Result<Vec<Event>, RecorderError> {
    let _ = recorder.authenticate(publications, encoder);
    match recorder.failure.get() {
        Some(error) => Err(error),
        None if recorder.pending_emissions.get() != 0 => Err(RecorderError::IncompleteEmission),
        None => Ok(std::mem::take(&mut *recorder.shared_events.borrow_mut())),
    }
}

/// Arm a recorder only around a fallible body for the exact current Preparing transaction.
pub fn record<T, E>(
    publications: &Publications,
    encoder: &mut wgpu::CommandEncoder,
    max_events: usize,
    body: impl FnOnce(&mut wgpu::CommandEncoder, &mut Recorder) -> Result<T, E>,
) -> RecordResult<T, E> {
    if reject_nested_scope() {
        return Err(RunError::Start(RecorderError::Nested));
    }
    let encoder_id = check_transaction(publications, encoder).map_err(RunError::Start)?;
    let scope = NEXT_SCOPE
        .try_update(Ordering::Relaxed, Ordering::Relaxed, |value| {
            value.checked_add(1)
        })
        .map_err(|_| RunError::Start(RecorderError::TokenExhausted))?;
    let failure = std::rc::Rc::new(std::cell::Cell::new(None));
    let shared_events =
        std::rc::Rc::new(RefCell::new(Vec::with_capacity(max_events.min(MAX_EVENTS))));
    let pending_emissions = std::rc::Rc::new(Cell::new(0));
    let limit = max_events.min(MAX_EVENTS);
    let state = std::rc::Rc::new(ActiveState {
        publications: publications.clone(),
        encoder: encoder_id,
        scope,
        limit,
        failure: std::rc::Rc::clone(&failure),
        shared_events: std::rc::Rc::clone(&shared_events),
        pending_emissions: std::rc::Rc::clone(&pending_emissions),
    });
    ACTIVE_SCOPE.with(|active| {
        *active.borrow_mut() = Some(ActiveScope {
            scope,
            encoder: encoder_id,
            state,
        });
    });
    let _guard = ScopeGuard {
        scope,
        failure: std::rc::Rc::clone(&failure),
    };
    let mut recorder = Recorder {
        publications: publications.clone(),
        encoder: encoder_id,
        scope,
        limit,
        failure: std::rc::Rc::clone(&failure),
        shared_events,
        pending_emissions,
    };
    match body(encoder, &mut recorder) {
        Err(error) => Err(RunError::Body(error)),
        Ok(value) => Ok((value, close_recorder(&mut recorder, publications, encoder))),
    }
}
