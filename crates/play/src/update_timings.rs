//! Formats Play's live update diagnostic from the viewer's CPU profiler.
use std::{io::Write as _, time::Duration};

use worldrunner_scene_viewer::cpu_profile::{CpuProfile, UpdateSpans};

const PHASES: [&str; 6] = ["total", "game", "scene", "render", "wait", "other"];
const ORIGINAL_STAGE_COUNT: usize = 12;
/// Each span and the phase its exclusive time counts toward. A span's exclusive time leaves out
/// the spans nested in it, so the parts of `play_scene` (`presentation_export` to
/// `lights_camera`) count toward the scene phase beside what `play_scene` itself still does.
/// `presentation_prepare` and `presentation_read` are the two halves of `presentation_export`.
/// The new render sub-spans stay at the end so the original twelve phase fields keep their place.
const STAGES: [(&str, usize); 46] = [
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
    ("host_advance", 1),
    ("driver_step", 2),
    ("presentation_snapshot", 2),
    ("adapter_mapping", 2),
    ("sync_snapshot", 2),
    ("material_uploads", 3),
    ("build", 3),
    ("sync_drain", 3),
    ("admission", 3),
    ("encode", 3),
    ("gpu_submit", 3),
    ("apply_cpu_results", 3),
    ("reclaim_poll", 4),
    ("compute_read_resolve", 4),
    ("read_resolve", 4),
    ("read_cpu_convert", 4),
    ("settle", 4),
    ("presentation_export", 2),
    ("presentation_prepare", 2),
    ("presentation_read", 2),
    ("scene_fetch", 2),
    ("ui_prepare", 2),
    ("scene_tables", 2),
    ("ui_update", 2),
    ("lights_camera", 2),
    ("viewer_acquire", 3),
    ("viewer_offscreen_admit", 3),
    ("viewer_scene_encode", 3),
    ("viewer_submit", 3),
    ("viewer_finish", 3),
    ("sync_render_drain", 3),
    ("screen_refresh", 2),
    ("screen_ui_read", 2),
    ("screen_textures", 2),
];

pub(super) fn begin() -> Result<CpuProfile, String> {
    let mut report = Report::default();
    CpuProfile::begin_updates(move |update| report.record(&update))
        .ok_or_else(|| "the CPU profile is already owned".to_string())
}

#[derive(Default)]
struct Report {
    samples: [Vec<Duration>; PHASES.len()],
}

impl Report {
    fn record(&mut self, update: &UpdateSpans<'_>) {
        if update.rows.iter().any(|row| row.stage == "sync_drain") {
            report_drains(update, &mut std::io::stderr().lock());
        }
        let (line, phases) = format_update(update);
        eprintln!("{line}");
        write_list_runs(update, &mut std::io::stderr().lock());
        if update.dropped == 0 {
            for (samples, duration) in self.samples.iter_mut().zip(phases) {
                samples.push(duration);
            }
        }
    }
}

fn format_update(update: &UpdateSpans<'_>) -> (String, [Duration; PHASES.len()]) {
    let mut stages = [Duration::ZERO; STAGES.len()];
    let mut phases = [Duration::ZERO; PHASES.len()];
    let mut meshes = "0";
    let mut screen = false;
    let mut advance = Duration::ZERO;
    let mut host = Duration::ZERO;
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
            "game_loop" => advance += row.duration,
            "host_advance" => host += row.exclusive,
            _ => {}
        }
        if let Some(index) = STAGES.iter().position(|&(name, _)| name == row.stage) {
            stages[index] += row.exclusive;
            phases[STAGES[index].1] += row.exclusive;
        }
    }
    phases[0] = update.total;
    phases[5] = update.total.saturating_sub(phases[1..5].iter().sum());
    let mut line = update_header(update, meshes, screen);
    write_stage_fields(
        &mut line,
        &stages,
        &phases,
        &StageTotals {
            host,
            advance,
            drains,
            drain_calls,
        },
    );
    write_detail_fields(&mut line, update);
    (line, phases)
}

fn update_header(update: &UpdateSpans<'_>, meshes: &str, screen: bool) -> String {
    let occupied = if screen { "current" } else { "unchanged" };
    format!(
        "[upd] F{} t={:.6} meshes={meshes} screen={occupied} dropped={} gap={:.6}",
        update.frame,
        update.elapsed.as_secs_f64(),
        update.dropped,
        update.gap.as_secs_f64(),
    )
}

struct StageTotals {
    host: Duration,
    advance: Duration,
    drains: Duration,
    drain_calls: usize,
}

fn write_stage_fields(
    line: &mut String,
    stages: &[Duration; STAGES.len()],
    phases: &[Duration; PHASES.len()],
    totals: &StageTotals,
) {
    use std::fmt::Write as _;

    // Before host_advance had its own span, its exclusive work belonged to game_loop.
    // Borrow the stage names instead of consuming STAGES, so the zip below yields
    // `(&str, Duration)` fields rather than references to the iterator items.
    let mut fields = STAGES
        .iter()
        .zip(stages.iter())
        .map(|(&(name, _), &value)| {
            (
                name,
                if name == "game_loop" {
                    value + totals.host
                } else {
                    value
                },
            )
        });
    for (name, value) in PHASES
        .iter()
        .copied()
        .zip(phases.iter().copied())
        .chain(fields.by_ref().take(ORIGINAL_STAGE_COUNT))
    {
        let _ = write!(line, " {name}={:.6}", value.as_secs_f64());
    }
    let _ = write!(
        line,
        " advance={:.6} sync_drain={:.6} drains={}",
        totals.advance.as_secs_f64(),
        totals.drains.as_secs_f64(),
        totals.drain_calls
    );
    for (stage, value) in fields {
        // The existing sync_drain field reports inclusive time for load-burst attribution.
        let name = if stage == "sync_drain" {
            "sync_drain_exclusive"
        } else {
            stage
        };
        let _ = write!(line, " {name}={:.6}", value.as_secs_f64());
    }
}

fn write_detail_fields(line: &mut String, update: &UpdateSpans<'_>) {
    use std::fmt::Write as _;

    for row in update.rows.iter().filter(|row| {
        matches!(
            row.stage,
            "offscreen_build_metrics"
                | "work_counters"
                | "mapper_counters"
                | "encode_counters"
                | "prior_submission"
                | "budget_submission"
        )
    }) {
        if let Some(detail) = &row.detail {
            let _ = write!(line, " {}", numeric_detail(row.stage, detail));
        }
    }
}

// Keep the two existing numeric formats readable by tools that sum repeated groups.
fn numeric_detail<'a>(stage: &str, detail: &'a str) -> &'a str {
    if stage == "offscreen_build_metrics"
        && let Some((numbers, _)) = detail.rsplit_once(" list_runs=")
    {
        return numbers;
    }
    detail
}

fn write_list_runs(update: &UpdateSpans<'_>, out: &mut impl std::io::Write) {
    if update.dropped != 0 {
        return;
    }
    let offers = update
        .rows
        .iter()
        .filter(|row| row.stage == "offscreen_build_metrics")
        .filter_map(|row| row.detail.as_deref());
    for (ordinal, detail) in offers.enumerate() {
        let Some((numbers, runs)) = detail.rsplit_once(" list_runs=") else {
            continue;
        };
        let mut fields = numbers.split_ascii_whitespace();
        let mut field = |name: &str| fields.find(|word| word.starts_with(name));
        if let [Some(planned), Some(reused), Some(draws), Some(sync)] = [
            "records_planned=",
            "records_reused=",
            "draws_planned=",
            "replay_sync=",
        ]
        .map(&mut field)
        {
            let _ = writeln!(
                out,
                "[list-runs] F{} offer0={ordinal} {planned} {reused} {draws} {sync} list_runs={runs}",
                update.frame
            );
        }
    }
}

fn report_drains(update: &UpdateSpans<'_>, stderr: &mut impl std::io::Write) {
    let mut start = None;
    let mut drain = 0;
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
                        numeric_detail(row.stage, row.detail.as_deref().unwrap_or_default())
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

    mod report_tests;

    #[test]
    fn update_timings_attribute_ordered_graphics_without_double_counting() {
        let profile = CpuProfile::begin_updates(|update| {
            let (line, phases) = format_update(&update);
            let field = |name: &str| {
                line.split_whitespace()
                    .filter_map(|word| word.split_once('='))
                    .find(|(key, _)| *key == name)
                    .map(|(_, value)| value.parse::<f64>().unwrap())
            };
            assert!(
                field("build").is_some_and(|seconds| seconds >= 0.005),
                "ordered graphics build missing from update: {line}"
            );
            let span = |stage: &str| update.rows.iter().find(|row| row.stage == stage).unwrap();
            let offer = span("offscreen_offer");
            let build = span("build");
            assert!(build.exclusive >= Duration::from_millis(5));
            assert_eq!(offer.exclusive + build.exclusive, offer.duration);
            assert_eq!(phases[3], offer.duration, "{line}");
            // Time outside the offer can include an arbitrary scheduling delay.
            assert_eq!(offer.duration + phases[5], update.total, "{line}");
            assert_eq!(phases[0], phases[1..].iter().sum());
        })
        .unwrap();
        CpuProfile::start_updates();
        CpuProfile::start_update(42);
        {
            let _offer = CpuProfile::span("offscreen_offer");
            let _build = CpuProfile::span("build");
            std::thread::sleep(Duration::from_millis(5));
        }
        CpuProfile::complete_update();
        drop(profile);
    }

    #[test]
    fn update_report_includes_encode_counters() {
        let detail = concat!(
            "operations_validated=2 operations_reused=5 draws_validated=9 ",
            "draws_fresh_checked=4 draws_packet_reused=11 draws_recorded=3 ",
            "bundles_built=1 bundles_executed=4 passes_begun=6 draw_ops_fresh=7 ",
            "draw_ops_unremembered=8 draw_ops_changed=1"
        );
        let (line, _) = format_update(&UpdateSpans {
            frame: 42,
            elapsed: Duration::ZERO,
            total: Duration::ZERO,
            gap: Duration::ZERO,
            rows: &[worldrunner_scene_viewer::cpu_profile::CpuSpan {
                frame: 42,
                stage: "encode_counters",
                duration: Duration::ZERO,
                exclusive: Duration::ZERO,
                detail: Some(detail.into()),
            }],
            dropped: 0,
        });
        let fields: Vec<_> = line.split_whitespace().collect();
        let mut keys = std::collections::BTreeSet::new();
        for field in detail.split_whitespace() {
            let (key, _) = field.split_once('=').unwrap();
            assert!(keys.insert(key), "duplicate key in fixture: {key}");
            assert!(fields.contains(&field), "{field} missing from {line}");
            let prefix = format!("{key}=");
            assert_eq!(
                fields
                    .iter()
                    .filter(|word| word.starts_with(&prefix))
                    .count(),
                1,
                "{line}"
            );
        }
        assert_eq!(line.matches("draws_fresh_checked=").count(), 1, "{line}");
        assert_eq!(line.matches("draws_packet_reused=").count(), 1, "{line}");
    }

    #[test]
    fn update_report_prints_two_encode_counter_groups_in_order() {
        let first = concat!(
            "operations_validated=1 operations_reused=2 draws_validated=3 ",
            "draws_fresh_checked=4 draws_packet_reused=5 draws_recorded=6 ",
            "bundles_built=7 bundles_executed=8 passes_begun=9 draw_ops_fresh=10 ",
            "draw_ops_unremembered=11 draw_ops_changed=12"
        );
        let second = concat!(
            "operations_validated=13 operations_reused=14 draws_validated=15 ",
            "draws_fresh_checked=16 draws_packet_reused=17 draws_recorded=18 ",
            "bundles_built=19 bundles_executed=20 passes_begun=21 draw_ops_fresh=22 ",
            "draw_ops_unremembered=23 draw_ops_changed=24"
        );
        let row = |detail: &str| worldrunner_scene_viewer::cpu_profile::CpuSpan {
            frame: 42,
            stage: "encode_counters",
            duration: Duration::ZERO,
            exclusive: Duration::ZERO,
            detail: Some(detail.into()),
        };
        let (line, _) = format_update(&UpdateSpans {
            frame: 42,
            elapsed: Duration::ZERO,
            total: Duration::ZERO,
            gap: Duration::ZERO,
            rows: &[row(first), row(second)],
            dropped: 0,
        });
        let position = |field: &str| {
            line.split_whitespace()
                .position(|word| word == field)
                .unwrap_or_else(|| panic!("{field} missing from {line}"))
        };
        let first_at = position("operations_validated=1");
        let second_at = position("operations_validated=13");
        assert!(first_at < second_at, "{line}");
        for field in first.split_whitespace().chain(second.split_whitespace()) {
            assert!(
                line.split_whitespace().any(|word| word == field),
                "{field} missing from {line}"
            );
        }
        assert_eq!(line.matches("operations_validated=").count(), 2, "{line}");
        assert_eq!(line.matches("draws_packet_reused=").count(), 2, "{line}");
    }
}
