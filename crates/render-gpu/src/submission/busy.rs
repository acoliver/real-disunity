//! What a refused call reports: the call itself and what holds the authority.
use super::SubmitError;
use std::fmt;
use std::panic::Location;
use std::thread::Thread;

/// The kinds of exclusion that refuse other work.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HoldKind {
    Frame,
    Capture,
    Configuration,
    Replacement,
}

impl fmt::Display for HoldKind {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(match self {
            Self::Frame => "an unsubmitted frame",
            Self::Capture => "an unfinished capture",
            Self::Configuration => "a configuration guard",
            Self::Replacement => "a replacement guard",
        })
    }
}

/// The live exclusion. It keeps the thread handle so that taking a hold formats nothing.
#[derive(Debug)]
pub(super) struct Hold {
    pub(super) kind: HoldKind,
    at: &'static Location<'static>,
    thread: Thread,
}

impl Hold {
    pub(super) fn new(kind: HoldKind, at: &'static Location<'static>) -> Self {
        Self {
            kind,
            at,
            thread: std::thread::current(),
        }
    }
}

/// What blocked a refused call.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Holder {
    /// Exclusion taken at `location` on `thread`.
    Held {
        kind: HoldKind,
        location: &'static Location<'static>,
        thread: String,
    },
    /// Nothing holds the authority, but the call needs an idle queue.
    InFlight { count: usize },
}

/// A call the authority refused because other work excludes it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Refusal {
    call: &'static str,
    at: &'static Location<'static>,
    thread: String,
    holder: Holder,
}

impl Refusal {
    /// The authority method that refused.
    pub fn call(&self) -> &'static str {
        self.call
    }

    /// Where that method was called.
    pub fn location(&self) -> &'static Location<'static> {
        self.at
    }

    pub fn thread(&self) -> &str {
        &self.thread
    }

    pub fn holder(&self) -> &Holder {
        &self.holder
    }
}

impl fmt::Display for Refusal {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            formatter,
            "the submission authority refused {} at {} on thread {}: ",
            self.call, self.at, self.thread
        )?;
        match &self.holder {
            Holder::Held {
                kind,
                location,
                thread,
            } => write!(
                formatter,
                "held by {kind} from {location} on thread {thread}"
            ),
            Holder::InFlight { count } => write!(formatter, "submissions in flight: {count}"),
        }
    }
}

/// Admits `call` when nothing holds the authority and no submission it must wait for is in
/// flight. Calls that tolerate work in flight pass zero.
pub(super) fn admit(
    hold: Option<&Hold>,
    in_flight: usize,
    call: &'static str,
    at: &'static Location<'static>,
) -> Result<(), SubmitError> {
    let holder = match hold {
        Some(hold) => Holder::Held {
            kind: hold.kind,
            location: hold.at,
            thread: thread_text(&hold.thread),
        },
        None if in_flight != 0 => Holder::InFlight { count: in_flight },
        None => return Ok(()),
    };
    Err(SubmitError::Busy(Box::new(Refusal {
        call,
        at,
        thread: thread_text(&std::thread::current()),
        holder,
    })))
}

fn thread_text(thread: &Thread) -> String {
    thread
        .name()
        .map_or_else(|| format!("{:?}", thread.id()), str::to_owned)
}
