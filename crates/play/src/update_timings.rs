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
const STAGES: [(&str, usize); 43] = [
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
    use std::fmt::Write as _;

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
    let occupied = if screen { "current" } else { "unchanged" };
    let mut line = format!(
        "[upd] F{} t={:.6} meshes={meshes} screen={occupied} dropped={} gap={:.6}",
        update.frame,
        update.elapsed.as_secs_f64(),
        update.dropped,
        update.gap.as_secs_f64(),
    );
    // Before host_advance had its own span, its exclusive work belonged to game_loop.
    let mut fields = STAGES.into_iter().zip(stages).map(|((name, _), value)| {
        (
            name,
            if name == "game_loop" {
                value + host
            } else {
                value
            },
        )
    });
    for (name, value) in PHASES
        .into_iter()
        .zip(phases)
        .chain(fields.by_ref().take(ORIGINAL_STAGE_COUNT))
    {
        let _ = write!(line, " {name}={:.6}", value.as_secs_f64());
    }
    let _ = write!(
        line,
        " advance={:.6} sync_drain={:.6} drains={drain_calls}",
        advance.as_secs_f64(),
        drains.as_secs_f64()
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
    (line, phases)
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

    #[test]
    fn prior_submission_status_is_evidence_outside_phase_totals() {
        use worldrunner_scene_viewer::cpu_profile::CpuSpan;
        let row = CpuSpan {
            stage: "prior_submission",
            frame: 8,
            duration: Duration::ZERO,
            exclusive: Duration::ZERO,
            detail: Some("prior_submission=completed_during_tick".to_string()),
        };
        let budget = CpuSpan {
            stage: "budget_submission",
            detail: Some("budget_submission=still_pending".to_string()),
            ..row
        };
        let total = Duration::from_millis(2);
        let (line, phases) = format_update(&UpdateSpans {
            frame: 8,
            elapsed: total,
            total,
            gap: Duration::ZERO,
            rows: &[row, budget],
            dropped: 0,
        });
        assert!(
            line.contains(" prior_submission=completed_during_tick"),
            "{line}"
        );
        assert!(line.contains(" budget_submission=still_pending"), "{line}");
        assert_eq!(phases[5], total);
    }

    #[test]
    fn every_timed_play_span_has_an_exclusive_report_row() {
        let sources = [
            include_str!("gpu_player/flush.rs"),
            include_str!("gpu_player/frame.rs"),
            include_str!("offscreen/adapter.rs"),
            include_str!("offscreen/adapter/reclaim.rs"),
            include_str!("offscreen/flush.rs"),
            include_str!("offscreen/flush/submission.rs"),
            include_str!("offscreen/flush/synchronous.rs"),
            include_str!("retained_driver.rs"),
            include_str!("retained_driver/scene_frame.rs"),
            include_str!("retained_driver/step.rs"),
            include_str!("window_script.rs"),
        ];
        let reported = STAGES
            .iter()
            .map(|&(name, _)| name)
            .collect::<std::collections::BTreeSet<_>>();
        let missing = sources
            .into_iter()
            .flat_map(span_names)
            .filter(|name| !reported.contains(name))
            .collect::<std::collections::BTreeSet<_>>();

        assert!(
            missing.is_empty(),
            "spans without a report row: {missing:?}"
        );
    }

    fn span_names(source: &str) -> impl Iterator<Item = &str> {
        source
            .split("span(\"")
            .skip(1)
            .filter_map(|suffix| suffix.split_once('"').map(|(name, _)| name))
    }

    #[test]
    fn viewer_render_sub_spans_report_as_render_phase_fields() {
        use worldrunner_scene_viewer::cpu_profile::CpuSpan;

        let row = |stage, ms, exclusive_ms| CpuSpan {
            stage,
            frame: 42,
            duration: Duration::from_millis(ms),
            exclusive: Duration::from_millis(exclusive_ms),
            detail: None,
        };
        let total = Duration::from_millis(40);
        let (line, phases) = format_update(&UpdateSpans {
            frame: 42,
            total,
            elapsed: total,
            gap: Duration::ZERO,
            rows: &[
                row("viewer_render", 30, 10),
                row("viewer_acquire", 2, 2),
                row("viewer_offscreen_admit", 6, 6),
                row("viewer_scene_encode", 8, 8),
                row("viewer_submit", 2, 2),
                row("viewer_finish", 2, 2),
            ],
            dropped: 0,
        });
        for (name, ms) in [
            ("viewer_render", 10),
            ("viewer_acquire", 2),
            ("viewer_offscreen_admit", 6),
            ("viewer_scene_encode", 8),
            ("viewer_submit", 2),
            ("viewer_finish", 2),
        ] {
            let field = format!("{name}={:.6}", f64::from(ms) / 1000.0);
            assert!(
                line.split_whitespace().any(|word| word == field),
                "missing {field}: {line}"
            );
        }
        // The sub-spans count to the render phase, and their exclusive times leave viewer_render
        // whole: 30 ms inclusive splits into 10 exclusive plus 2 + 6 + 8 + 2 + 2.
        assert_eq!(phases[3], Duration::from_millis(30));
        assert_eq!(phases[0], phases[1..].iter().sum());
    }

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
            assert!(phases[3] >= Duration::from_millis(5));
            assert!(phases[5] < Duration::from_millis(1), "{line}");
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
    fn worker_thread_spans_count_in_their_stage_total() {
        let field = |line: &str, name: &str| {
            line.split_whitespace()
                .filter_map(|word| word.split_once('='))
                .find(|(key, _)| *key == name)
                .map(|(_, value)| value.parse::<f64>().unwrap())
        };
        let profile = CpuProfile::begin_updates(move |update| {
            let (line, phases) = format_update(&update);
            assert!(
                field(&line, "viewer_submit").is_some_and(|seconds| seconds >= 0.004),
                "{line}"
            );
            assert!(phases[3] >= Duration::from_millis(4), "{line}");
        })
        .unwrap();
        CpuProfile::start_updates();
        CpuProfile::start_update(9);
        let spans = CpuProfile::worker();
        let spans = std::thread::spawn(move || {
            let recorder = spans.install().unwrap();
            CpuProfile::frame(9);
            {
                let _span = CpuProfile::span("viewer_submit");
                std::thread::sleep(Duration::from_millis(4));
            }
            drop(recorder);
            spans
        })
        .join()
        .unwrap();
        CpuProfile::merge(spans.take());
        CpuProfile::complete_update();
        drop(profile);
    }

    #[test]
    fn update_timings_preserve_inclusive_load_burst_fields() {
        use worldrunner_scene_viewer::cpu_profile::CpuSpan;

        let row = |stage, ms, exclusive_ms| CpuSpan {
            stage,
            frame: 42,
            duration: Duration::from_millis(ms),
            exclusive: Duration::from_millis(exclusive_ms),
            detail: None,
        };
        let total = Duration::from_millis(20);
        let (line, phases) = format_update(&UpdateSpans {
            frame: 42,
            total,
            elapsed: total,
            gap: Duration::ZERO,
            rows: &[
                row("game_loop", 20, 7),
                row("sync_drain", 10, 2),
                row("sync_drain", 3, 3),
                row("build", 8, 8),
            ],
            dropped: 0,
        });
        assert!(
            line.contains(
                " viewer_scene=0.000000 advance=0.020000 sync_drain=0.013000 drains=2 host_advance=0.000000 driver_step="
            ),
            "{line}"
        );
        assert!(line.contains(" sync_drain_exclusive=0.005000 "), "{line}");
        assert_eq!(phases[1], Duration::from_millis(7));
        assert_eq!(phases[3], Duration::from_millis(13));
        assert_eq!(phases[5], Duration::ZERO);
    }
    #[test]
    fn the_update_line_shows_the_time_a_flush_waits_for_the_render_thread() {
        use worldrunner_scene_viewer::cpu_profile::CpuSpan;

        let total = Duration::from_millis(20);
        let (line, phases) = format_update(&UpdateSpans {
            frame: 7,
            total,
            elapsed: total,
            gap: Duration::ZERO,
            rows: &[CpuSpan {
                stage: "sync_render_drain",
                frame: 7,
                duration: Duration::from_millis(4),
                exclusive: Duration::from_millis(4),
                detail: None,
            }],
            dropped: 0,
        });
        assert!(line.contains(" sync_render_drain=0.004000"), "{line}");
        assert_eq!(phases[3], Duration::from_millis(4), "counts toward render");
    }

    #[test]
    fn steady_update_report_includes_build_spans_and_cache_counts() {
        let fields = [
            "offscreen_offer_targets=0.001000",
            "offscreen_offer_plan=0.002000",
            "offscreen_offer_pack_constants=0.003000",
            "offscreen_offer_upload=0.004000",
            "offscreen_offer_finish=0.005000",
            "blocks_packed=1",
            "blocks_reused=2",
            "plans_selected=3",
            "plans_reused=4",
            "descriptions_rebuilt=5",
            "descriptions_reused=6",
            "pipelines_built=7",
            "pipeline_hit=8",
            "renderer_list_plan_ns=1234",
            "mesh_list_plan_ns=5678",
            "renderer_list_plan_calls=1",
            "mesh_list_plan_calls=2",
        ];
        let (line, _) = format_update(&UpdateSpans {
            frame: 42,
            elapsed: Duration::ZERO,
            total: Duration::ZERO,
            gap: Duration::ZERO,
            rows: &[worldrunner_scene_viewer::cpu_profile::CpuSpan {
                frame: 42,
                stage: "offscreen_build_metrics",
                duration: Duration::ZERO,
                exclusive: Duration::ZERO,
                detail: Some(
                    concat!(
                        "offscreen_offer_targets=0.001000 offscreen_offer_plan=0.002000 ",
                        "offscreen_offer_pack_constants=0.003000 offscreen_offer_upload=0.004000 ",
                        "offscreen_offer_finish=0.005000 blocks_packed=1 blocks_reused=2 ",
                        "plans_selected=3 plans_reused=4 descriptions_rebuilt=5 ",
                        "descriptions_reused=6 pipelines_built=7 pipeline_hit=8 ",
                        "renderer_list_plan_ns=1234 mesh_list_plan_ns=5678 ",
                        "renderer_list_plan_calls=1 mesh_list_plan_calls=2 list_runs=0:3"
                    )
                    .into(),
                ),
            }],
            dropped: 0,
        });
        for field in fields {
            assert!(
                line.split_whitespace().any(|word| word == field),
                "missing {field}: {line}"
            );
        }
    }

    #[test]
    fn host_advance_reports_nested_work_without_changing_phase_totals() {
        use worldrunner_scene_viewer::cpu_profile::CpuSpan;

        let row = |stage, ms, exclusive_ms| CpuSpan {
            stage,
            frame: 42,
            duration: Duration::from_millis(ms),
            exclusive: Duration::from_millis(exclusive_ms),
            detail: None,
        };
        let total = Duration::from_millis(20);
        let format = |rows: &[CpuSpan]| {
            format_update(&UpdateSpans {
                frame: 42,
                total,
                elapsed: total,
                gap: Duration::ZERO,
                rows,
                dropped: 0,
            })
        };
        let (legacy, original_phases) = format(&[
            row("game_loop", 12, 9),
            row("snapshot", 1, 1),
            row("managed_render", 2, 2),
        ]);
        let (line, phases) = format(&[
            row("game_loop", 12, 6),
            row("host_advance", 6, 3),
            row("snapshot", 1, 1),
            row("managed_render", 2, 2),
        ]);
        for field in [
            " advance=0.012000 ",
            " game_loop=0.009000 ",
            " game=0.009000 ",
        ] {
            assert!(legacy.contains(field), "{legacy}");
            assert!(line.contains(field), "{line}");
        }
        assert_eq!(phases, original_phases);
        assert!(line.contains(" host_advance=0.003000 "), "{line}");
        assert!(line.contains(" snapshot=0.001000 "), "{line}");
        assert!(line.contains(" managed_render=0.002000 "), "{line}");
        assert_eq!(phases[5], Duration::from_millis(8));
        assert_eq!(
            phases[0],
            phases[1..].iter().sum::<Duration>(),
            "{phases:?} {line}"
        );
    }
    #[test]
    fn update_report_includes_scene_work_counters() {
        let (line, _) = format_update(&UpdateSpans {
            frame: 42,
            elapsed: Duration::ZERO,
            total: Duration::ZERO,
            gap: Duration::ZERO,
            rows: &[worldrunner_scene_viewer::cpu_profile::CpuSpan {
                frame: 42,
                stage: "work_counters",
                duration: Duration::ZERO,
                exclusive: Duration::ZERO,
                detail: Some("scene_objects_prepared=0 scene_object_edits=0".into()),
            }],
            dropped: 0,
        });
        let fields: Vec<_> = line.split_whitespace().collect();
        assert!(fields.contains(&"scene_objects_prepared=0"), "{line}");
        assert!(fields.contains(&"scene_object_edits=0"), "{line}");
    }

    #[test]
    fn update_report_keeps_repeated_mapper_details_inside_adapt() {
        use worldrunner_scene_viewer::cpu_profile::CpuSpan;

        let total = Duration::from_millis(12);
        let adapt = Duration::from_millis(8);
        let detail =
            "renderer_list_ns=1200 renderer_list_calls=4 mesh_list_ns=900 mesh_list_calls=3";
        let counters = || CpuSpan {
            frame: 42,
            stage: "mapper_counters",
            duration: Duration::ZERO,
            exclusive: Duration::ZERO,
            detail: Some(detail.into()),
        };
        let (line, phases) = format_update(&UpdateSpans {
            frame: 42,
            elapsed: total,
            total,
            gap: Duration::ZERO,
            rows: &[
                counters(),
                counters(),
                CpuSpan {
                    frame: 42,
                    stage: "adapt",
                    duration: adapt,
                    exclusive: adapt,
                    detail: None,
                },
            ],
            dropped: 0,
        });
        assert_eq!(line.matches(detail).count(), 2, "{line}");
        assert!(line.contains(" adapt=0.008000 "), "{line}");
        let zero = Duration::ZERO;
        let other = Duration::from_millis(4);
        assert_eq!(phases, [total, zero, adapt, zero, zero, other]);
    }

    #[test]
    fn update_report_includes_mapper_counters() {
        let (line, _) = format_update(&UpdateSpans {
            frame: 42,
            elapsed: Duration::ZERO,
            total: Duration::ZERO,
            gap: Duration::ZERO,
            rows: &[worldrunner_scene_viewer::cpu_profile::CpuSpan {
                frame: 42,
                stage: "mapper_counters",
                duration: Duration::ZERO,
                exclusive: Duration::ZERO,
                detail: Some("globals_records=1 globals_clones=2 view_layers_built=3".into()),
            }],
            dropped: 0,
        });
        let fields: Vec<_> = line.split_whitespace().collect();
        for field in [
            "globals_records=1",
            "globals_clones=2",
            "view_layers_built=3",
        ] {
            assert!(fields.contains(&field), "{line}");
        }
    }

    #[test]
    fn update_report_includes_renderer_cache_counters() {
        let detail = concat!(
            "renderers_reused=100 renderers_remapped=12 remap_view=1 remap_mesh=2 ",
            "remap_slots=3 remap_readings=4 remap_new=2 renderer_cache_dropped=1 ",
            "renderer_cache_prev=112 renderer_cache_now=113 per_draw_builds=5 ",
            "main_light_picks=6 renderer_mappings=7 light_agreements=8"
        );
        let (line, _) = format_update(&UpdateSpans {
            frame: 42,
            elapsed: Duration::ZERO,
            total: Duration::ZERO,
            gap: Duration::ZERO,
            rows: &[worldrunner_scene_viewer::cpu_profile::CpuSpan {
                frame: 42,
                stage: "mapper_counters",
                duration: Duration::ZERO,
                exclusive: Duration::ZERO,
                detail: Some(detail.into()),
            }],
            dropped: 0,
        });
        let fields: Vec<_> = line.split_whitespace().collect();
        for field in detail.split_whitespace() {
            assert!(fields.contains(&field), "{field} missing from {line}");
        }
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
    fn update_report_splits_play_scene_into_scene_stage_fields() {
        use worldrunner_scene_viewer::cpu_profile::CpuSpan;

        let row = |stage, ms| CpuSpan {
            stage,
            frame: 42,
            duration: Duration::from_millis(ms),
            exclusive: Duration::from_millis(ms),
            detail: None,
        };
        let total = Duration::from_millis(70);
        let (line, phases) = format_update(&UpdateSpans {
            frame: 42,
            total,
            elapsed: total,
            gap: Duration::ZERO,
            rows: &[
                row("play_scene", 10),
                row("presentation_export", 5),
                row("scene_fetch", 15),
                row("ui_prepare", 10),
                row("scene_tables", 20),
                row("ui_update", 4),
                row("lights_camera", 6),
            ],
            dropped: 0,
        });
        for (name, ms) in [
            ("presentation_export", 5),
            ("scene_fetch", 15),
            ("ui_prepare", 10),
            ("scene_tables", 20),
            ("ui_update", 4),
            ("lights_camera", 6),
        ] {
            let field = format!("{name}={:.6}", f64::from(ms) / 1000.0);
            assert!(line.split_whitespace().any(|word| word == field), "{line}");
        }
        // Exclusive times leave out nested spans, so the parts add to play_scene's own 10 ms.
        assert_eq!(phases[2], Duration::from_millis(70));
        assert_eq!(phases[0], phases[1..].iter().sum());
    }

    #[test]
    fn update_report_splits_presentation_export_into_prepare_and_read() {
        use worldrunner_scene_viewer::cpu_profile::CpuSpan;

        let row = |stage, ms| CpuSpan {
            stage,
            frame: 42,
            duration: Duration::from_millis(ms),
            exclusive: Duration::from_millis(ms),
            detail: None,
        };
        let counters = "scene_objects_prepared=0 scene_object_edits=0 presentation=changed \
                        prepare_decision=ui feed_transform=1 feed_ui=2 extract_world=0.000000 \
                        extract_ui_orders=0.001500 extract_meshes=0.000000 \
                        extract_lights=0.000000 compose_ui=0.000250";
        let total = Duration::from_millis(40);
        let (line, phases) = format_update(&UpdateSpans {
            frame: 42,
            total,
            elapsed: total,
            gap: Duration::ZERO,
            rows: &[
                row("play_scene", 3),
                row("presentation_export", 2),
                row("presentation_prepare", 20),
                row("presentation_read", 9),
                CpuSpan {
                    detail: Some(counters.into()),
                    ..row("work_counters", 0)
                },
            ],
            dropped: 0,
        });
        let words: Vec<_> = line.split_whitespace().collect();
        for field in [
            "presentation_export=0.002000",
            "presentation_prepare=0.020000",
            "presentation_read=0.009000",
        ] {
            assert!(words.contains(&field), "missing {field}: {line}");
        }
        for field in counters.split_whitespace() {
            assert!(words.contains(&field), "missing {field}: {line}");
        }
        // Both halves are scene work, so the scene phase still adds up to the update.
        assert_eq!(phases[2], Duration::from_millis(34));
        assert_eq!(phases[0], phases[1..].iter().sum());
    }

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

    #[test]
    fn complete_updates_report_ranges_once_in_offer_order_without_changing_numeric_rows() {
        use worldrunner_scene_viewer::cpu_profile::CpuSpan;
        let first = "records_planned=2 records_reused=0 draws_planned=1 replay_sync=1";
        let second = "records_planned=3 records_reused=1 draws_planned=0 replay_sync=0";
        let row = |stage, detail| CpuSpan {
            stage,
            frame: 42,
            duration: Duration::ZERO,
            exclusive: Duration::ZERO,
            detail,
        };
        let mut rows = [
            row("sync_snapshot", None),
            row(
                "offscreen_build_metrics",
                Some(format!("{first} list_runs=-")),
            ),
            row("sync_drain", None),
            row(
                "offscreen_build_metrics",
                Some(format!("{second} list_runs=0:1,3:4")),
            ),
        ];
        let output = |rows: &[CpuSpan], dropped| {
            let update = UpdateSpans {
                frame: 42,
                elapsed: Duration::ZERO,
                total: Duration::ZERO,
                gap: Duration::ZERO,
                rows,
                dropped,
            };
            let mut runs = Vec::new();
            write_list_runs(&update, &mut runs);
            let mut drains = Vec::new();
            report_drains(&update, &mut drains);
            (
                format_update(&update).0,
                drains,
                String::from_utf8(runs).unwrap(),
            )
        };
        let (line, drains, runs) = output(&rows, 0);
        assert_eq!(
            runs,
            format!(
                "[list-runs] F42 offer0=0 {first} list_runs=-\n[list-runs] F42 offer0=1 {second} list_runs=0:1,3:4\n"
            )
        );
        let dropped = output(&rows, 1);
        assert!(dropped.2.is_empty());
        rows[1].detail = Some(first.into());
        rows[3].detail = Some(second.into());
        assert_eq!(output(&rows, 0), (line, drains, String::new()));
        assert_eq!(output(&rows, 1), dropped);
    }
}
