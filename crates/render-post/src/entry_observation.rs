//! Test evidence from the live authored loop and typed native work.

use std::cell::RefCell;
use worldrunner_render_gpu::{flight::CompletionTicket, submission::Publications};

use crate::{
    DrawContext, PassEntry,
    contracts::{RasterId, RasterPass},
};

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Recording {
    Entry(PassEntry),
    Work {
        kind: WorkKind,
        workload: RasterId,
        entry: Option<PassEntry>,
    },
    Draw {
        workload: RasterId,
        color_targets: Vec<ColorTarget>,
        entry: Option<PassEntry>,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WorkKind {
    Dispatch,
    TextureReadback,
    BufferReadback,
}

#[derive(Debug)]
pub struct Record {
    pub frame: Publications,
    pub recording: Recording,
}

#[derive(Debug)]
pub struct ComposedCapture {
    pub frame: Publications,
    pub serial: u64,
    pub ticket: CompletionTicket,
}

#[derive(Debug, Default)]
pub struct Observation {
    pub recordings: Vec<Record>,
    pub captures: Vec<ComposedCapture>,
}

thread_local! {
    static ACTIVE: RefCell<Option<Observation>> = const { RefCell::new(None) };
}

pub fn observe(run: impl FnOnce()) -> Observation {
    struct Reset;
    impl Drop for Reset {
        fn drop(&mut self) {
            ACTIVE.take();
        }
    }
    assert!(ACTIVE.replace(Some(Observation::default())).is_none());
    let _reset = Reset;
    run();
    let Some(observation) = ACTIVE.take() else {
        panic!("active observation");
    };
    observation
}

pub fn observing() -> bool {
    ACTIVE.with_borrow(Option::is_some)
}

/// Adds what another thread observed of work this thread waited for.
pub fn absorb(observation: Observation) {
    ACTIVE.with_borrow_mut(|active| {
        if let Some(active) = active {
            active.recordings.extend(observation.recordings);
            active.captures.extend(observation.captures);
        }
    });
}

pub fn composed_capture(capture: ComposedCapture) {
    ACTIVE.with_borrow_mut(|active| {
        if let Some(active) = active {
            active.captures.push(capture);
        }
    });
}

pub(crate) fn draw(pass: &RasterPass, context: Option<&DrawContext>) {
    if observing() {
        record(Recording::Draw {
            workload: pass.id,
            color_targets: color_targets(pass),
            entry: context.map(|context| context.entry),
        });
    }
}

/// Backing texture shape, independent of the packet's record order and subresource views.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ColorTarget {
    pub extent: [u32; 2],
    pub levels: u32,
}

fn color_targets(pass: &RasterPass) -> Vec<ColorTarget> {
    pass.colors
        .iter()
        .flatten()
        .map(|color| {
            let texture = color.view.view().texture();
            ColorTarget {
                extent: [texture.width(), texture.height()],
                levels: texture.mip_level_count(),
            }
        })
        .collect()
}

pub(crate) fn record(recording: Recording) {
    ACTIVE.with_borrow_mut(|active| {
        if let Some(active) = active
            && let Some(frame) = Publications::current()
        {
            active.recordings.push(Record { frame, recording });
        }
    });
}
