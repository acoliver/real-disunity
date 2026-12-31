//! What a command line scripts in a play window: the keys that arrive at chosen game frames, the
//! step each frame takes, the frames kept as captures and the frame after which the window closes.
//! The original games and the built players run the same script, so the two drivers differ only in
//! what they extract from the world.
//!
//! Frames are the game's: frame N is the Nth time the script advanced the game, counting from zero.
//! The viewer may update more often than that. It repeats an update until a frame is submitted, and
//! a requested capture is taken by a later frame than the one that asked for it. While a capture
//! is outstanding the script holds the game where it is, so the image is the one after the frame
//! that asked for it, with that frame's UI.

use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;
use std::time::{Duration, Instant};

use worldrunner_disunity_runtime::DisunityHost;
use worldrunner_scene_viewer::{
    CaptureRequestError, RetainedCaptureOutcome, RetainedEvent, RetainedEventHost, RetainedHost,
    RetainedInput, RetainedTick,
};
use worldrunner_world_simulation::{InputAction, PointerButton, PointerEvent, TextInput};

#[cfg(feature = "test-support")]
use crate::AuthoredProducerOutcome;
use crate::{
    PlayError, PlayerWindow, ScheduledKey, TerminalCapture, driver::Capture, keys::window_key_code,
};

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ScheduledPointer {
    pub frame: u64,
    pub event: PointerEvent,
}

pub(crate) fn validate_pointer_events(
    events: &[ScheduledPointer],
    max_frames: Option<u64>,
) -> Result<(), String> {
    for event in events {
        if max_frames.is_some_and(|max| event.frame >= max) {
            return Err(format!(
                "pointer event frame {} is outside the run",
                event.frame
            ));
        }
        let valid = match event.event {
            PointerEvent::Moved([x, y])
            | PointerEvent::Wheel(
                worldrunner_world_simulation::PointerWheel::Lines([x, y])
                | worldrunner_world_simulation::PointerWheel::Pixels([x, y]),
            ) => x.is_finite() && y.is_finite(),
            PointerEvent::Button { button, .. } => matches!(
                button,
                PointerButton::Left | PointerButton::Right | PointerButton::Middle
            ),
            PointerEvent::Cancel => true,
        };
        if !valid {
            return Err(format!("pointer event at frame {} is invalid", event.frame));
        }
    }
    Ok(())
}

/// What one update of the viewer does with the game.
#[derive(Debug, PartialEq)]
pub(crate) enum Turn {
    /// The game stays as it is: a requested capture has not arrived, or the last frame is done.
    Held,
    /// The game receives `keys` and advances by `step`, which makes it frame `frame`.
    Advance {
        frame: u64,
        keys: Vec<(u16, bool)>,
        pointer_events: Vec<PointerEvent>,
        step: Duration,
    },
}

pub(crate) struct CaptureCheck(Box<dyn FnOnce() -> Result<Option<CheckedCapture>, PlayError>>);

impl CaptureCheck {
    pub(crate) fn new(
        check: impl FnOnce() -> Result<Option<CheckedCapture>, PlayError> + 'static,
    ) -> Self {
        Self(Box::new(check))
    }

    fn run(self) -> Result<Option<CheckedCapture>, PlayError> {
        (self.0)()
    }
}

pub(crate) struct CheckedCapture {
    pub(crate) terminal: TerminalCapture,
    #[cfg(feature = "test-support")]
    pub(crate) producer: Option<AuthoredProducerOutcome>,
}

#[cfg(feature = "test-support")]
pub(crate) struct DisplayRequest {
    pub(crate) points: [[u32; 2]; 2],
    pub(crate) extent: [u32; 2],
}

#[cfg(feature = "test-support")]
struct PendingDisplay {
    generation: u64,
    request: DisplayRequest,
}

/// The terminal image of a selected display offer, which needs a completed capture, a checked
/// terminal image and no earlier selection.
#[cfg(feature = "test-support")]
fn selected_terminal(
    completed: bool,
    taken: bool,
    capture: Option<&CheckedCapture>,
) -> Result<&TerminalCapture, PlayError> {
    let refuse = |why: &str| PlayError::Invalid(why.into());
    if !completed {
        return Err(refuse("selected display capture was not completed"));
    }
    let capture = capture.ok_or_else(|| refuse("selected display offer has no terminal image"))?;
    if taken {
        return Err(refuse("duplicate selected display capture"));
    }
    Ok(&capture.terminal)
}

struct PendingCapture {
    frame: u64,
    refused_from: Option<u64>,
    // A later capture of the same frame must not write a cancelled request’s file.
    session_file: Option<PathBuf>,
    check: Option<CaptureCheck>,
    #[cfg(feature = "test-support")]
    display: Option<PendingDisplay>,
}

/// A capture that is due but not asked for, because the viewer refused the generation it would
/// have shown. The game holds at its frame until the viewer takes the request.
struct KeptCapture {
    frame: u64,
    check: Option<CaptureCheck>,
    #[cfg(feature = "test-support")]
    display: Option<DisplayRequest>,
}

/// Whether `error` names an accepted generation that settings refusal discarded.
fn awaits_refusal(viewer: &RetainedHost, error: &CaptureRequestError) -> bool {
    matches!(error, CaptureRequestError::UnknownGeneration { generation }
        if *generation <= viewer.accepted_generation())
}

pub(crate) struct WindowScript {
    keys: Vec<ScheduledKey>,
    pointer_events: Vec<ScheduledPointer>,
    fixed_dt: Option<Duration>,
    max_frames: Option<u64>,
    capture_frames: BTreeSet<u64>,
    /// The files of the captures that are not written yet, by game frame.
    unwritten: Vec<(u64, PathBuf)>,
    /// The game time the frames so far advanced.
    simulated: Duration,
    /// The game frames advanced so far.
    advanced: u64,
    /// Requested captures not delivered yet, by request id, with the game frame they belong to.
    pending: BTreeMap<u64, PendingCapture>,
    kept: Option<KeptCapture>,
    captures: Vec<Capture>,
    /// Game frames lost to refused settings, reported when the run finishes.
    cancelled: BTreeSet<u64>,
    /// Game frames with a capture the viewer cancelled, for any reason.
    withdrawn: BTreeSet<u64>,
    /// The withdrawn frames once the viewer has shut down, which cancels every pending capture.
    /// Before that a cancellation is not an error.
    lost_at_shutdown: BTreeSet<u64>,
    terminal_captures: Vec<CheckedCapture>,
    /// First generation discarded by the latest settings refusal, retained across retries.
    refused_generation: Option<u64>,
    #[cfg(feature = "test-support")]
    display_evidence: Option<crate::DisplayCaptureEvidence>,
    /// When the oldest outstanding capture was asked for.
    asked: Option<Instant>,
    /// When the game frame whose time is running began.
    started: Option<Instant>,
    /// How long each game frame took from its update to its presented frame, or to its capture
    /// when it asked for one.
    times: Vec<Duration>,
}

impl WindowScript {
    pub(crate) fn new(window: &PlayerWindow) -> Self {
        Self {
            keys: window.keys.clone(),
            pointer_events: window.pointer_events.clone(),
            fixed_dt: window.fixed_dt,
            max_frames: window.max_frames,
            capture_frames: window.captured_frames(),
            unwritten: window.capture_files.clone(),
            simulated: Duration::ZERO,
            advanced: 0,
            pending: BTreeMap::new(),
            kept: None,
            captures: Vec::new(),
            cancelled: BTreeSet::new(),
            withdrawn: BTreeSet::new(),
            lost_at_shutdown: BTreeSet::new(),
            terminal_captures: Vec::new(),
            refused_generation: None,
            #[cfg(feature = "test-support")]
            display_evidence: None,
            asked: None,
            started: None,
            times: Vec::new(),
        }
    }

    /// Sends a key to the game at the time it arrives: after the last advanced frame, where the
    /// next update reads it.
    pub(crate) fn push_key(
        host: &mut DisunityHost,
        code: u16,
        pressed: bool,
    ) -> Result<(), PlayError> {
        let at = host.input_time()? + Duration::from_nanos(1);
        Ok(host.push_key(at, code, pressed)?)
    }

    pub(crate) fn push_pointer(
        host: &mut DisunityHost,
        event: PointerEvent,
    ) -> Result<(), PlayError> {
        let at = host.input_time()? + Duration::from_nanos(1);
        Ok(host.push_pointer(at, event)?)
    }

    fn push_focus(host: &mut DisunityHost, focused: bool) -> Result<(), PlayError> {
        let at = host.input_time()? + Duration::from_nanos(1);
        Ok(host.push_focus(at, focused)?)
    }

    pub(crate) fn push_text(host: &mut DisunityHost, text: &TextInput) -> Result<(), PlayError> {
        let at = host.input_time()? + Duration::from_nanos(1);
        Ok(host.push_text(at, text)?)
    }

    /// What this update does. It holds the game while a capture is outstanding and once the last
    /// frame is done. Otherwise it is the next game frame, with the keys scheduled for that frame
    /// and the frame's step: the fixed one when the window has it, else the time the viewer took
    /// (none for the first frame).
    pub(crate) fn next(&mut self, tick: &RetainedTick) -> Turn {
        if self.holding() {
            return Turn::Held;
        }
        let step = self.fixed_dt.unwrap_or(if self.advanced == 0 {
            Duration::ZERO
        } else {
            tick.dt
        });
        self.scheduled_turn(step)
    }

    /// Whether a capture is outstanding or still to be asked for.
    fn capturing(&self) -> bool {
        !self.pending.is_empty() || self.kept.is_some()
    }

    pub(crate) fn holding(&self) -> bool {
        self.capturing() || self.finished()
    }

    pub(crate) fn scheduled_turn(&mut self, step: Duration) -> Turn {
        let frame = self.advanced;
        self.advanced += 1;
        Turn::Advance {
            frame,
            keys: self
                .keys
                .iter()
                .filter(|key| key.frame == frame)
                .map(|key| (key.code, key.pressed))
                .collect(),
            pointer_events: self
                .pointer_events
                .iter()
                .filter(|event| event.frame == frame)
                .map(|event| event.event)
                .collect(),
            step,
        }
    }

    /// Delivers the keys of an advancing `turn` to the game, then advances it by the turn's step.
    pub(crate) fn advance(
        &mut self,
        host: &mut DisunityHost,
        turn: &Turn,
    ) -> Result<(), PlayError> {
        let Turn::Advance {
            keys,
            pointer_events,
            step,
            ..
        } = turn
        else {
            return Ok(());
        };
        self.started = Some(Instant::now());
        for (code, pressed) in keys {
            Self::push_key(host, *code, *pressed)?;
        }
        for event in pointer_events {
            Self::push_pointer(host, *event)?;
        }
        let nanos = u64::try_from(step.as_nanos())
            .map_err(|_| PlayError::Invalid("frame delta too long".into()))?;
        {
            let _host_advance =
                worldrunner_scene_viewer::cpu_profile::CpuProfile::span("host_advance");
            host.advance_with_render_span(nanos, 1_000_000_000, || {
                worldrunner_scene_viewer::cpu_profile::CpuProfile::span("managed_render")
            })?;
        }
        self.simulated += *step;
        Ok(())
    }

    /// The game frames advanced so far.
    pub(crate) fn advanced(&self) -> u64 {
        self.advanced
    }

    /// The game frames whose captures were asked for and have not arrived.
    #[cfg(test)]
    pub(crate) fn pending_frames(&self) -> Vec<u64> {
        self.pending.values().map(|pending| pending.frame).collect()
    }

    /// How long each game frame took, as the window and the headless runs report it.
    pub(crate) fn times(&self) -> &[Duration] {
        &self.times
    }

    /// The game frame the last update advanced to, when the window keeps it and has not asked for
    /// it yet.
    pub(crate) fn due_capture(&self) -> Option<u64> {
        let frame = self.advanced.checked_sub(1)?;
        (self.capture_frames.contains(&frame)
            && !self.pending.values().any(|pending| pending.frame == frame))
        .then_some(frame)
    }

    /// Notes that the capture of `frame` was asked for as `id`.
    #[cfg(test)]
    pub(crate) fn requested(&mut self, id: u64, frame: u64) {
        self.requested_with_check(
            id,
            frame,
            None,
            None,
            #[cfg(feature = "test-support")]
            None,
        );
    }

    /// Notes a checked capture request, keeping its one-shot validation with the request id.
    fn requested_with_check(
        &mut self,
        id: u64,
        frame: u64,
        session_file: Option<PathBuf>,
        check: Option<CaptureCheck>,
        #[cfg(feature = "test-support")] display: Option<PendingDisplay>,
    ) {
        self.pending.insert(
            id,
            PendingCapture {
                frame,
                refused_from: None,
                session_file,
                check,
                #[cfg(feature = "test-support")]
                display,
            },
        );
        self.asked.get_or_insert_with(Instant::now);
    }

    /// The oldest outstanding capture's frame, when it was asked for longer than `limit` ago.
    pub(crate) fn overdue(&self, limit: Duration) -> Option<u64> {
        if self.asked?.elapsed() <= limit {
            return None;
        }
        self.pending
            .values()
            .map(|pending| pending.frame)
            .chain(self.kept.iter().map(|kept| kept.frame))
            .min()
    }

    /// Asks for the frame the last update advanced to, when the window keeps it.
    pub(crate) fn request_capture(&mut self, viewer: &mut RetainedHost) -> Result<(), PlayError> {
        self.request_capture_checked(
            viewer,
            None,
            #[cfg(feature = "test-support")]
            None,
        )
    }

    /// Asks for `frame` to be written to `file`. Returns false, with nothing asked for, when the
    /// viewer has refused the generation it would show; the caller asks again.
    pub(crate) fn request_session_capture(
        &mut self,
        viewer: &mut RetainedHost,
        frame: u64,
        file: PathBuf,
    ) -> Result<bool, PlayError> {
        let generation = self.direct_capture_generation(
            viewer.accepted_generation(),
            viewer.statistics().map(|stats| stats.generation),
            viewer.preparations_in_flight(),
        );
        let id = match viewer.request_capture(generation) {
            Ok(id) => id,
            Err(error) if awaits_refusal(viewer, &error) => return Ok(false),
            Err(error) => return Err(PlayError::Invalid(format!("capture {frame}: {error}"))),
        };
        self.requested_with_check(
            id,
            frame,
            Some(file),
            None,
            #[cfg(feature = "test-support")]
            None,
        );
        Ok(true)
    }

    pub(crate) fn request_capture_checked(
        &mut self,
        viewer: &mut RetainedHost,
        check: Option<CaptureCheck>,
        #[cfg(feature = "test-support")] display: Option<DisplayRequest>,
    ) -> Result<(), PlayError> {
        if self.kept.is_some() {
            return self.retry_capture(viewer);
        }
        let Some(frame) = self.due_capture() else {
            return Ok(());
        };
        self.ask(
            viewer,
            KeptCapture {
                frame,
                check,
                #[cfg(feature = "test-support")]
                display,
            },
        )
    }

    /// Asks again for the capture kept from a refused generation, if there is one.
    pub(crate) fn retry_capture(&mut self, viewer: &mut RetainedHost) -> Result<(), PlayError> {
        self.kept
            .take()
            .map_or(Ok(()), |wanted| self.ask(viewer, wanted))
    }

    /// Asks for `wanted`, or keeps it when the viewer has refused the generation it would show.
    fn ask(&mut self, viewer: &mut RetainedHost, wanted: KeptCapture) -> Result<(), PlayError> {
        let frame = wanted.frame;
        let generation = self.direct_capture_generation(
            viewer.accepted_generation(),
            Some(viewer.published_generation()),
            viewer.preparations_in_flight(),
        );
        #[cfg(feature = "test-support")]
        let requested = match &wanted.display {
            Some(request) => {
                viewer.request_capture_with_display_diagnostic(generation, request.points)
            }
            None => viewer.request_capture(generation),
        };
        #[cfg(not(feature = "test-support"))]
        let requested = viewer.request_capture(generation);
        let id = match requested {
            Ok(id) => id,
            Err(error) if awaits_refusal(viewer, &error) => {
                self.asked.get_or_insert_with(Instant::now);
                self.kept = Some(wanted);
                return Ok(());
            }
            Err(error) => return Err(PlayError::Invalid(format!("capture {frame}: {error}"))),
        };
        self.requested_with_check(
            id,
            frame,
            None,
            wanted.check,
            #[cfg(feature = "test-support")]
            wanted.display.map(|request| PendingDisplay {
                generation,
                request,
            }),
        );
        Ok(())
    }

    // Only outstanding requests can belong to the discarded suffix. The capture event
    // supplies the generation, including for earlier work that was already dispatched.
    fn settings_refused(&mut self, first: u64) {
        for request in self.pending.values_mut() {
            request.refused_from.get_or_insert(first);
        }
        self.refused_generation = Some(first);
    }

    /// A refusal discards queued generations without rolling back the accepted counter.
    /// Use the restored frame until the viewer accepts new work.
    fn direct_capture_generation(
        &self,
        accepted: u64,
        submitted: Option<u64>,
        pending: usize,
    ) -> u64 {
        match (self.refused_generation, submitted, pending) {
            (Some(first), Some(frame), 0) if frame < first && first <= accepted => frame,
            _ => accepted,
        }
    }

    /// Handles what the window reports: a key the game has reaches it, presented frames close the
    /// time of the game frame that made them, delivered captures are kept, and the window closes
    /// once the script has run.
    pub(crate) fn event(
        &mut self,
        host: &mut DisunityHost,
        viewer: &mut RetainedEventHost<'_>,
        event: &RetainedEvent,
    ) -> Result<(), String> {
        match event {
            // A script supplies the game input for the whole run. Desktop focus and
            // device events must not cancel or interfere with the scripted stream.
            RetainedEvent::Input(input)
                if self.keys.is_empty() && self.pointer_events.is_empty() =>
            {
                if let RetainedInput::Key {
                    key,
                    physical,
                    pressed,
                    repeat: false,
                    ..
                } = input
                    && let Some(code) = window_key_code(key, *physical)
                {
                    Self::push_key(host, code, *pressed).map_err(|error| error.to_string())?;
                }
                match forwarded(input) {
                    Some(InputAction::Pointer(event)) => {
                        Self::push_pointer(host, event).map_err(|error| error.to_string())?;
                    }
                    Some(InputAction::Focus(focused)) => {
                        Self::push_focus(host, focused).map_err(|error| error.to_string())?;
                    }
                    Some(InputAction::Text(text)) => {
                        Self::push_text(host, &text).map_err(|error| error.to_string())?;
                    }
                    Some(InputAction::Key(..) | InputAction::Axis(..)) | None => {}
                }
            }
            RetainedEvent::SettingsRefused { generation, .. } => self.settings_refused(*generation),
            RetainedEvent::Presented { .. } => self.close_time(),
            RetainedEvent::Shutdown => self.shut_down(),
            RetainedEvent::Capture {
                id,
                generation,
                outcome,
            } => {
                self.receive_capture(*id, outcome, *generation)
                    .map_err(|error| error.to_string())?;
                self.close_time();
            }
            _ => {}
        }
        if self.finished() {
            viewer.request_exit();
        }
        Ok(())
    }

    /// Shutdown cancels every pending capture before it is reported, so the frames withdrawn by
    /// now are ones the run lost.
    fn shut_down(&mut self) {
        self.lost_at_shutdown.append(&mut self.withdrawn);
        self.cancelled
            .extend(self.kept.take().map(|kept| kept.frame));
    }

    /// Ends the running game frame's time unless it waits for its capture.
    fn close_time(&mut self) {
        if self.capturing() {
            return;
        }
        if let Some(started) = self.started.take() {
            self.times.push(started.elapsed());
        }
    }

    /// Takes the viewer's answer to one capture request. A cancelled frame is noted here, while
    /// the request still names it, in case shutdown is what cancelled it.
    fn receive_capture(
        &mut self,
        id: u64,
        outcome: &RetainedCaptureOutcome,
        generation: u64,
    ) -> Result<(), PlayError> {
        if matches!(outcome, RetainedCaptureOutcome::Cancelled)
            && let Some(request) = self.pending.get(&id)
        {
            self.withdrawn.insert(request.frame);
        }
        self.delivered(id, outcome, generation)
    }

    /// Write only the files owned by this request. A direct capture can share a frame
    /// number with a cancelled scheduled capture of a different scene.
    fn delivered(
        &mut self,
        id: u64,
        outcome: &RetainedCaptureOutcome,
        generation: u64,
    ) -> Result<(), PlayError> {
        let Some(frame) = self.pending.remove(&id) else {
            return Ok(());
        };
        if !self.capturing() {
            self.asked = None;
        }
        let completed = matches!(outcome, RetainedCaptureOutcome::Completed { .. });
        if matches!(outcome, RetainedCaptureOutcome::Cancelled)
            && frame.refused_from.is_some_and(|first| generation >= first)
        {
            self.cancelled.insert(frame.frame);
            return Ok(());
        }
        #[cfg(feature = "test-support")]
        let checked = completed || frame.display.is_some();
        #[cfg(not(feature = "test-support"))]
        let checked = completed;
        if !checked {
            return Ok(());
        }
        let terminal_capture = frame.check.map(CaptureCheck::run).transpose()?.flatten();
        #[cfg(feature = "test-support")]
        let display = frame
            .display
            .map(|pending| {
                use crate::retained_driver::display_capture::{DisplayJoin, join_display};

                let taken = self.display_evidence.is_some();
                join_display(&DisplayJoin {
                    id,
                    event_generation: generation,
                    accepted_generation: pending.generation,
                    play_frame: frame.frame,
                    points: pending.request.points,
                    extent: pending.request.extent,
                    outcome,
                    terminal: selected_terminal(completed, taken, terminal_capture.as_ref())?,
                })
            })
            .transpose()?;
        if let RetainedCaptureOutcome::Completed { image, .. } = outcome {
            let capture = Capture {
                frame: frame.frame,
                width: image.viewport.width,
                height: image.viewport.height,
                pixels: image.pixels.clone(),
            };
            self.write_owned_files(frame.session_file, &capture)?;
            if let Some(terminal_capture) = terminal_capture {
                self.terminal_captures.push(terminal_capture);
            }
            #[cfg(feature = "test-support")]
            if let Some(display) = display {
                self.display_evidence = Some(display);
            }
            self.captures.push(capture);
        }
        Ok(())
    }

    fn write_owned_files(
        &mut self,
        session_file: Option<PathBuf>,
        capture: &Capture,
    ) -> Result<(), PlayError> {
        if let Some(file) = session_file {
            return Self::write_file(capture, &file);
        }
        // An earlier request for this frame may have been cancelled.
        self.cancelled.remove(&capture.frame);
        self.withdrawn.remove(&capture.frame);
        self.write_scheduled_files(capture)
    }

    fn write_scheduled_files(&mut self, capture: &Capture) -> Result<(), PlayError> {
        let (due, later): (Vec<_>, Vec<_>) = std::mem::take(&mut self.unwritten)
            .into_iter()
            .partition(|(frame, _)| *frame == capture.frame);
        self.unwritten = later;
        for (_, file) in due {
            Self::write_file(capture, &file)?;
        }
        Ok(())
    }

    fn write_file(capture: &Capture, file: &std::path::Path) -> Result<(), PlayError> {
        let frame = capture.frame;
        capture
            .write_png(file)
            .map_err(|error| PlayError::Invalid(format!("writing frame {frame}: {error}")))?;
        println!("frame {frame} captured to {}", file.display());
        Ok(())
    }

    #[cfg(feature = "test-support")]
    pub(crate) fn take_display_evidence(&mut self) -> Option<crate::DisplayCaptureEvidence> {
        self.display_evidence.take()
    }

    /// Whether the last game frame is advanced and every capture arrived.
    pub(crate) fn finished(&self) -> bool {
        self.max_frames.is_some_and(|max| self.advanced >= max) && !self.capturing()
    }

    pub(crate) fn take_terminal_captures(&mut self) -> Vec<CheckedCapture> {
        std::mem::take(&mut self.terminal_captures)
    }

    /// The captures the run kept, once every file asked for has been written.
    ///
    /// # Errors
    /// Names missing files, requested frames lost to refused settings and, once the viewer has
    /// shut down, frames whose captures it cancelled. A frame without a file is named once.
    pub(crate) fn finish(&mut self) -> Result<Vec<Capture>, PlayError> {
        let mut missing: Vec<String> = self
            .unwritten
            .iter()
            .map(|(frame, file)| format!("frame {frame} to {}", file.display()))
            .collect();
        let unfiled = |frame: &&u64| !self.unwritten.iter().any(|(number, _)| number == *frame);
        missing.extend(
            self.cancelled
                .iter()
                .filter(unfiled)
                .map(|frame| format!("frame {frame} cancelled after settings refusal")),
        );
        missing.extend(
            self.lost_at_shutdown
                .difference(&self.cancelled)
                .filter(unfiled)
                .map(|frame| format!("frame {frame} cancelled at shutdown")),
        );
        if !missing.is_empty() {
            return Err(PlayError::Invalid(format!(
                "{} requested frames were not captured: {}",
                missing.len(),
                missing.join(", ")
            )));
        }
        Ok(std::mem::take(&mut self.captures))
    }
}

#[cfg(test)]
#[path = "window_script_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "window_script_shutdown_tests.rs"]
mod shutdown_tests;

/// The window input Play forwards to the host besides keys, which go through [`WindowScript`]'s key path:
/// pointer, focus, and committed text and IME composition, so a text field such as a save name can be typed into.
pub(crate) fn forwarded(input: &RetainedInput) -> Option<InputAction> {
    input.simulation_action().filter(|action| {
        matches!(
            action,
            InputAction::Pointer(_) | InputAction::Focus(_) | InputAction::Text(_)
        )
    })
}
