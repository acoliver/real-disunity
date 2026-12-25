//! Where a flush or a frame of offscreen work spent its time and what it held, for the run's
//! report. Counts and times only; nothing of the game's data leaves the decoders.

use std::fmt::Write as _;
use std::time::Duration;

use worldrunner_render_program::unity::offscreen::ViewCounts;

use super::report::Reclaimed;

/// The time a flush or frame spent in each of its steps.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Phases {
    /// Loading and uploading what the snapshot names and mapping it onto a frame.
    pub adapt: Duration,
    /// Planning the draws, packing their constants and choosing their programs
    /// (`OffscreenState::build`), including the builds that followed a refused frame.
    pub build: Duration,
    /// Of `build`, the time the draws spent choosing and building their programs.
    pub programs: Duration,
    /// Recording the operations and the dispatches, submitting them and waiting.
    pub submit: Duration,
    /// Times the whole frame was refused and its parts were built alone to find the ones the
    /// state refuses: the record the refusal names, or else each render texture and each record.
    pub refusals: usize,
    /// The builds of one render texture or one record alone that followed.
    pub probes: usize,
    /// Programs the draws built, and the bytes of constants the kept draws upload.
    pub programs_built: usize,
    pub constants_bytes: u64,
    /// The buffers the constants went into, the most bytes one held, the blocks packed and the
    /// blocks that shared an earlier slice.
    pub constants_buffers: usize,
    pub constants_largest: u64,
    pub constants_blocks: usize,
    pub constants_shared: usize,
    /// The builds of the work (a flush builds one for each run of records, split further when a
    /// run plans more draws than the host's budget), the most draws one of them held planned at
    /// once, and the texture views the builds made and reused.
    pub builds: usize,
    pub draws_held_most: usize,
    pub views_created: usize,
    pub views_reused: usize,
}

impl Phases {
    /// Adds `other`'s times and counts to these.
    pub fn add(&mut self, other: &Self) {
        self.adapt += other.adapt;
        self.build += other.build;
        self.programs += other.programs;
        self.submit += other.submit;
        self.refusals += other.refusals;
        self.probes += other.probes;
        self.programs_built += other.programs_built;
        self.constants_bytes += other.constants_bytes;
        self.constants_buffers += other.constants_buffers;
        self.constants_largest = self.constants_largest.max(other.constants_largest);
        self.constants_blocks += other.constants_blocks;
        self.constants_shared += other.constants_shared;
        self.builds += other.builds;
        self.draws_held_most = self.draws_held_most.max(other.draws_held_most);
        self.views_created += other.views_created;
        self.views_reused += other.views_reused;
    }

    /// Counts one build that planned `draws` at once and made and reused `views`.
    pub fn note_build(&mut self, draws: usize, views: ViewCounts) {
        self.builds += 1;
        self.draws_held_most = self.draws_held_most.max(draws);
        self.views_created += views.created;
        self.views_reused += views.reused;
    }

    /// The planner's counts as a report line.
    #[must_use]
    pub fn planner_line(&self) -> String {
        format!(
            "builds {}, most draws held in one build {}, texture views made {} and reused {}",
            self.builds, self.draws_held_most, self.views_created, self.views_reused
        )
    }
}

/// One flush or frame as the run's report lists it.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct WorkTrace {
    /// `flush` or `frame`.
    pub kind: &'static str,
    /// The records the world listed and the frame records built from them.
    pub records: usize,
    pub built: usize,
    /// Camera renders, the draws they recorded and the draws they left out for any cause.
    pub camera_renders: usize,
    pub drawn: usize,
    pub left_out: usize,
    /// Bytes the runtime held before and after.
    pub live_before: u64,
    pub live_after: u64,
    /// What the work gave back to make room, and what it uploaded again after giving back.
    pub reclaimed: Reclaimed,
    pub phases: Phases,
    /// Why the work was refused, if it was.
    pub error: Option<String>,
}

impl WorkTrace {
    /// The trace as a report line.
    #[must_use]
    pub fn line(&self, index: usize) -> String {
        let seconds = |time: Duration| time.as_secs_f64();
        let mut line = format!(
            "{} {index}: records {}, built {}, camera renders {} drew {} left out {}, programs \
             built {}, constants {} bytes in {} buffers (largest {}, {} blocks, {} shared), held {} then {} \
             bytes, adapt {:.1} s, build {:.1} s \
             (programs {:.1} s), submit {:.1} s, whole-frame refusals {} with {} builds alone, {}",
            self.kind,
            self.records,
            self.built,
            self.camera_renders,
            self.drawn,
            self.left_out,
            self.phases.programs_built,
            self.phases.constants_bytes,
            self.phases.constants_buffers,
            self.phases.constants_largest,
            self.phases.constants_blocks,
            self.phases.constants_shared,
            self.live_before,
            self.live_after,
            seconds(self.phases.adapt),
            seconds(self.phases.build),
            seconds(self.phases.programs),
            seconds(self.phases.submit),
            self.phases.refusals,
            self.phases.probes,
            self.phases.planner_line(),
        );
        write!(line, ", {}", self.reclaimed.line()).ok();
        if let Some(error) = &self.error {
            write!(line, ", refused: {error}").ok();
        }
        line
    }
}
