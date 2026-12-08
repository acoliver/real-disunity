//! Formats Play's live update diagnostic from the viewer's CPU profiler.
use std::{io::Write as _, time::Duration};

use worldrunner_scene_viewer::cpu_profile::{CpuProfile, UpdateSpans};

const PHASES: [&str; 6] = ["total", "game", "scene", "render", "wait", "other"];
const STAGES: [(&str, usize); 12] = [
    ("adapt", 2),
    ("game_loop", 1),
    ("managed_render", 3),
    ("offscreen_offer", 3),
    ("offscreen_poll", 4),
    ("play_scene", 2),
    ("present", 4),
    ("snapshot", 2),
    ("surface_acquire", 4),
    ("viewer_poll", 4),
    ("viewer_render", 3),
    ("viewer_scene", 2),
];

pub(super) fn begin() -> CpuProfile {
    let mut report = Report::default();
    CpuProfile::begin_updates(move |update| report.record(&update))
        .expect("play owns the CPU profile")
}

#[derive(Default)]
struct Report {
    samples: [Vec<Duration>; PHASES.len()],
}

impl Report {
    fn record(&mut self, update: &UpdateSpans<'_>) {
        let mut stages = [Duration::ZERO; STAGES.len()];
        let mut phases = [Duration::ZERO; PHASES.len()];
        let mut meshes = "0";
        let mut screen = false;
        let mut advance = Duration::ZERO;
        let mut drains = Duration::ZERO;
        let mut drain_calls = 0;
        for row in update.rows {
            match row.stage {
                "meshes" => meshes = row.detail.as_deref().unwrap_or("0"),
                "game_screen_write" => screen = true,
                "sync_drain" => {
                    drains += row.duration;
                    drain_calls += 1;
                }
                stage => {
                    if stage == "game_loop" {
                        advance += row.duration;
                    }
                    if let Some(index) = STAGES.iter().position(|&(name, _)| name == stage) {
                        stages[index] += row.exclusive;
                        phases[STAGES[index].1] += row.exclusive;
                    }
                }
            }
        }
        if drain_calls != 0 {
            report_drains(update);
        }
        phases[0] = update.total;
        phases[5] = update.total.saturating_sub(phases[1..5].iter().sum());
        let occupied = if screen { "current" } else { "unchanged" };
        let mut line = format!(
            "[upd] F{} t={:.6} meshes={meshes} screen={occupied} dropped={} gap={:.6}",
            update.frame,
            update.elapsed.as_secs_f64(),
            update.dropped,
            update.gap.as_secs_f64(),
        );
        for (name, value) in PHASES
            .into_iter()
            .zip(phases)
            .chain(STAGES.into_iter().map(|(name, _)| name).zip(stages))
        {
            use std::fmt::Write as _;
            let _ = write!(line, " {name}={:.6}", value.as_secs_f64());
        }
        eprintln!(
            "{line} advance={:.6} sync_drain={:.6} drains={drain_calls}",
            advance.as_secs_f64(),
            drains.as_secs_f64()
        );
        if update.dropped == 0 {
            for (samples, duration) in self.samples.iter_mut().zip(phases) {
                samples.push(duration);
            }
        }
    }
}

fn report_drains(update: &UpdateSpans<'_>) {
    let mut start = None;
    let mut drain = 0;
    let mut stderr = std::io::stderr().lock();
    for (index, row) in update.rows.iter().enumerate() {
        match row.stage {
            "sync_snapshot" => start = Some(index),
            "sync_drain" => {
                drain += 1;
                for row in &update.rows[start.take().unwrap_or(index)..=index] {
                    let _ = writeln!(
                        stderr,
                        "[drain-phase] f{} drain={drain} {} ns={} {}",
                        row.frame,
                        row.stage,
                        row.duration.as_nanos(),
                        row.detail.as_deref().unwrap_or_default()
                    );
                }
            }
            _ => {}
        }
    }
}

impl Drop for Report {
    fn drop(&mut self) {
        let mut stderr = std::io::stderr().lock();
        for (name, samples) in PHASES.into_iter().zip(&mut self.samples) {
            if let Some(line) = summary_line(name, samples) {
                let _ = writeln!(stderr, "{line}");
            }
        }
    }
}

fn summary_line(name: &str, samples: &mut [Duration]) -> Option<String> {
    samples.sort_unstable();
    let len = samples.len();
    let upper = samples.get(len / 2)?.as_secs_f64();
    let lower = samples[(len - 1) / 2].as_secs_f64();
    let median = f64::midpoint(lower, upper);
    let p90 = samples[len - 1 - len / 10].as_secs_f64();
    Some(format!(
        "[upd-summary] {name} median={median:.6} p90={p90:.6}"
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn update_timings_summary_uses_midpoint_median_and_nearest_rank_p90() {
        let mut samples = [12, 1, 4, 2, 5, 3, 6, 7, 8, 9]
            .map(Duration::from_secs)
            .to_vec();
        assert_eq!(
            summary_line("scene", &mut samples).as_deref(),
            Some("[upd-summary] scene median=5.500000 p90=9.000000")
        );
        assert_eq!(summary_line("scene", &mut []), None);
    }

    #[test]
    fn update_timings_are_off_by_default_and_take_no_argument() {
        let parse = |args: &[&str]| super::super::parse(args.iter().map(ToString::to_string));
        let default = parse(&["--player", "Game_Data", "--size", "1280x720"]).unwrap();
        assert!(!default.update_phase_timers);
        let enabled = parse(&[
            "--player",
            "Game_Data",
            "--update-phase-timers",
            "--size",
            "1280x720",
        ])
        .unwrap();
        assert!(enabled.update_phase_timers);
        assert!(enabled.check_update_timings().is_ok());
        let headless = parse(&["--player", "Game_Data", "--update-phase-timers"]).unwrap();
        assert!(headless.check_update_timings().is_err());
    }
}
