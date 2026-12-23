//! What planning one draw list did to the state the whole build shares, as a journal that a later
//! build applies again instead of visiting the list's draws.
//!
//! A list imports textures and buffers into the build's tracker, writes the cells of its
//! attachments, places blocks in the constants plan and adds to the counts. A replay does each of
//! these in the same order, after proving that it would come out the same: every import returns the
//! allocation key it returned, every allocation the list touched is at the versions it was at, and
//! every block lands where it landed. Nothing of the list is applied unless all of it holds.

use std::collections::BTreeSet;

use worldrunner_render_post::contracts::AllocationKey;

use crate::ids::TextureId;
use crate::resources::BufferHandle;

use super::constants_plan::Segment;
use super::counts::DrawCounts;
use super::plan::Services;
use super::tracker::{Imported, WrittenState};
use super::vertices;

/// The allocations a texture import gave.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) struct Keys {
    primary: AllocationKey,
    color: Option<AllocationKey>,
    depth: Option<AllocationKey>,
}

impl Keys {
    fn of(imported: &Imported) -> Self {
        Self {
            primary: imported.primary,
            color: imported.color,
            depth: imported.depth,
        }
    }

    fn all(self) -> impl Iterator<Item = AllocationKey> {
        [Some(self.primary), self.color, self.depth]
            .into_iter()
            .flatten()
    }
}

/// One thing a list did to the tracker.
pub(super) enum Event {
    Texture {
        id: TextureId,
        keys: Keys,
    },
    Buffer {
        handle: BufferHandle,
        key: AllocationKey,
    },
    /// A write of one cell, with the version the cell had.
    Write {
        key: AllocationKey,
        cell: (u32, u32),
        before: u32,
    },
}

/// The events of the list being planned, noted only while a list is being captured.
#[derive(Default)]
pub(super) struct Journal {
    recording: bool,
    events: Vec<Event>,
}

impl Journal {
    pub(super) fn start(&mut self) {
        self.recording = true;
        self.events.clear();
    }

    pub(super) fn is_recording(&self) -> bool {
        self.recording
    }

    pub(super) fn stop(&mut self) -> Vec<Event> {
        self.recording = false;
        std::mem::take(&mut self.events)
    }

    pub(super) fn texture(&mut self, id: TextureId, imported: &Imported) {
        if self.recording {
            self.events.push(Event::Texture {
                id,
                keys: Keys::of(imported),
            });
        }
    }

    pub(super) fn buffer(&mut self, handle: BufferHandle, key: AllocationKey) {
        if self.recording {
            self.events.push(Event::Buffer { handle, key });
        }
    }

    pub(super) fn write(&mut self, key: AllocationKey, cell: (u32, u32), before: u32) {
        if self.recording {
            self.events.push(Event::Write { key, cell, before });
        }
    }
}

/// What a list left behind when it was planned, taken from the scope it was planned in.
pub(super) struct Closed {
    pub(super) counts: DrawCounts,
    pub(super) missing: BTreeSet<String>,
    pub(super) events: Vec<Event>,
    pub(super) segment: Segment,
}

impl Closed {
    /// Whether every draw of the list was drawn or skipped for a reason its inputs decide, so a
    /// replay of it cannot hide a draw that was left out.
    pub(super) fn complete(&self) -> bool {
        let counts = &self.counts;
        counts.unmatched == 0
            && counts.missing_texture == 0
            && counts.missing_channel == 0
            && counts.feedback_loop == 0
            && counts.missing_buffers.is_empty()
    }
}

/// The check that stopped a list's effects from being applied again, in the order the checks run.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum EffectsRefusal {
    /// An import of a texture or buffer of the list gave another allocation.
    Imports,
    /// An allocation the list touched is at other writes or versions than when it was planned.
    Tracker,
    /// The constants plan would place the list's blocks elsewhere.
    Constants,
}

/// The effects of a list on the build's shared state.
pub(super) struct Effects {
    events: Vec<Event>,
    /// The writes each allocation the list touched had counted before the list.
    entry: Vec<(AllocationKey, WrittenState)>,
    /// The version of each buffer the list imported.
    buffers: Vec<(AllocationKey, u32)>,
    segment: Segment,
    counts: DrawCounts,
    missing: BTreeSet<String>,
}

impl Effects {
    /// The effects of the list just planned, whose `closed` scope held them.
    pub(super) fn capture(svc: &Services<'_>, closed: Closed) -> Self {
        let mut keys = BTreeSet::new();
        let mut buffers = BTreeSet::new();
        for event in &closed.events {
            match event {
                Event::Texture { keys: held, .. } => keys.extend(held.all()),
                Event::Buffer { key, .. } => {
                    buffers.insert(*key);
                }
                Event::Write { key, .. } => {
                    keys.insert(*key);
                }
            }
        }
        let entry = keys
            .into_iter()
            .map(|key| (key, entry_state(svc, key, &closed.events)))
            .collect();
        let mut counts = closed.counts;
        counts.programs_built = 0;
        counts.program_time = std::time::Duration::ZERO;
        Self {
            buffers: buffers
                .into_iter()
                .map(|key| (key, svc.tracker.buffer_version(key)))
                .collect(),
            events: closed.events,
            entry,
            segment: closed.segment,
            counts,
            missing: closed.missing,
        }
    }

    /// Does what planning the list did, when it would come out as it did. Nothing is done when any
    /// part would differ, and the refusal names the first check that failed.
    pub(super) fn apply(&self, svc: &mut Services<'_>) -> Result<(), EffectsRefusal> {
        self.apply_with(svc, &self.segment)
    }

    /// As [`apply`](Self::apply), with the constants of `segment` in place of those the list was
    /// planned with. The segment must hold the pushes of the list's own segment.
    pub(super) fn apply_with(
        &self,
        svc: &mut Services<'_>,
        segment: &Segment,
    ) -> Result<(), EffectsRefusal> {
        if !self.imports_agree(svc) {
            return Err(EffectsRefusal::Imports);
        }
        if !self.tracker_agrees(svc) {
            return Err(EffectsRefusal::Tracker);
        }
        if !svc.constants.replay(segment) {
            return Err(EffectsRefusal::Constants);
        }
        for event in &self.events {
            if let Event::Write { key, cell, .. } = event {
                svc.tracker.write(*key, cell.0, cell.1);
            }
        }
        svc.counts.absorb(&self.counts);
        svc.missing.extend(self.missing.iter().cloned());
        Ok(())
    }

    /// The constants the list pushed when it was planned.
    pub(super) fn segment(&self) -> &Segment {
        &self.segment
    }

    /// Takes the constants of a list that was replayed packed again as the ones it was planned with.
    pub(super) fn adopt_segment(&mut self, segment: Segment) {
        self.segment = segment;
    }

    /// Imports again what the list imported, which is harmless whatever follows, and checks that
    /// each gives the allocation it gave.
    fn imports_agree(&self, svc: &mut Services<'_>) -> bool {
        self.events.iter().all(|event| match event {
            Event::Texture { id, keys } => svc
                .import(*id)
                .is_ok_and(|(imported, _)| Keys::of(&imported) == *keys),
            Event::Buffer { handle, key } => {
                vertices::import(svc, *handle).is_ok_and(|imported| imported == *key)
            }
            Event::Write { .. } => true,
        })
    }

    fn tracker_agrees(&self, svc: &Services<'_>) -> bool {
        self.entry
            .iter()
            .all(|(key, state)| svc.tracker.written_state(*key) == *state)
            && self
                .buffers
                .iter()
                .all(|(key, version)| svc.tracker.buffer_version(*key) == *version)
    }
}

/// What the build had written to `key` before the list: what it has now, less the list's writes.
fn entry_state(svc: &Services<'_>, key: AllocationKey, events: &[Event]) -> WrittenState {
    let mut state = svc.tracker.written_state(key);
    for event in events.iter().rev() {
        if let Event::Write {
            key: written,
            cell,
            before,
        } = event
            && *written == key
        {
            state.undo(*cell, *before);
        }
    }
    state
}
