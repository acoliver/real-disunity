//! The `offscreen_build_metrics` row of the update report: where one build spent its time and what
//! it reused.

use worldrunner_render_program::runtime::RuntimeStats;
use worldrunner_render_program::unity::offscreen::{BuildKind, BuildMetrics, ReplayMetrics};

/// The row for a build measured by `metrics`, with the runtime counters before and after it.
pub(super) fn offer_detail(
    metrics: &BuildMetrics,
    before: RuntimeStats,
    after: RuntimeStats,
    kind: BuildKind,
) -> String {
    format!(
        "offscreen_offer_targets={:.6} offscreen_offer_plan={:.6} offscreen_offer_pack_constants={:.6} offscreen_offer_upload={:.6} offscreen_offer_finish={:.6} blocks_packed={} blocks_reused={} plans_selected={} plans_reused={} lists_replayed={} lists_built={} draws_replayed={} records_planned={} records_reused={} draws_planned={} descriptions_rebuilt={} descriptions_reused={} pipelines_built={} pipeline_hit={} renderer_list_plan_ns={} mesh_list_plan_ns={} renderer_list_plan_calls={} mesh_list_plan_calls={} {}",
        metrics.targets.get().as_secs_f64(),
        metrics
            .plan
            .get()
            .saturating_sub(metrics.pack_constants.get())
            .as_secs_f64(),
        metrics.pack_constants.get().as_secs_f64(),
        metrics.upload.get().as_secs_f64(),
        metrics.finish.get().as_secs_f64(),
        after.blocks_packed - before.blocks_packed,
        after.blocks_reused - before.blocks_reused,
        after.plans_selected - before.plans_selected,
        after.plans_reused - before.plans_reused,
        after.lists_replayed - before.lists_replayed,
        after.lists_built - before.lists_built,
        after.draws_replayed - before.draws_replayed,
        metrics.records_planned.get(),
        metrics.records_reused.get(),
        metrics.draws_planned.get(),
        metrics.descriptions_rebuilt.get(),
        metrics.descriptions_reused.get(),
        after.pipelines_built - before.pipelines_built,
        after.pipeline_hits - before.pipeline_hits,
        metrics.renderer_list_plan_ns.get().as_nanos(),
        metrics.mesh_list_plan_ns.get().as_nanos(),
        metrics.renderer_list_plan_calls.get(),
        metrics.mesh_list_plan_calls.get(),
        replay_fields(metrics.replay.get(), kind),
    )
}

fn replay_fields(replay: ReplayMetrics, kind: BuildKind) -> impl std::fmt::Display {
    struct Fields(ReplayMetrics, BuildKind);
    impl std::fmt::Display for Fields {
        fn fmt(&self, out: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            let Self(replay, kind) = self;
            write!(
                out,
                "replay_sync={} replay_eligible={} replay_disabled={} replay_missing_none={} replay_missing_ordinary={} replay_missing_sync={} replay_effects={} replay_effects_imports={} replay_effects_tracker={} replay_effects_constants={} replay_stamp_list={} replay_stamp_list_shape={} replay_stamp_list_draws={} replay_stamp_list_values={} replay_stamp_globals={} replay_stamp_globals_reads={} replay_stamp_globals_rest={} replay_stamp_globals_no_plan={} replay_stamp_globals_repack={} replay_stamp_globals_effects={} replay_global_diffs={} replay_stamp_state_names={} replay_stamp_record={} replay_stamp_draws={} replay_stamp_world={} replay_repacked={}",
                u8::from(*kind == BuildKind::Sync),
                replay.eligible,
                replay.disabled,
                replay.missing_none,
                replay.missing_ordinary,
                replay.missing_sync,
                replay.effects,
                replay.effects_imports,
                replay.effects_tracker,
                replay.effects_constants,
                replay.stamp_list,
                replay.stamp_list_shape,
                replay.stamp_list_draws,
                replay.stamp_list_values,
                replay.stamp_globals,
                replay.stamp_globals_reads,
                replay.stamp_globals_rest,
                replay.stamp_globals_no_plan,
                replay.stamp_globals_repack,
                replay.stamp_globals_effects,
                replay.global_diffs,
                replay.stamp_state_names,
                replay.stamp_record,
                replay.stamp_draws,
                replay.stamp_world,
                replay.repacked,
            )
        }
    }
    Fields(replay, kind)
}

/// Appends the half-open runs of slots holding a `Draws` record, such as
/// ` list_runs=0:1,50:51,52:628`, or ` list_runs=-` when the frame holds none.
pub(super) fn append_list_runs(
    detail: &mut String,
    records: &[worldrunner_render_program::unity::offscreen::frame::Record],
) {
    use std::fmt::Write as _;
    use worldrunner_render_program::unity::offscreen::frame::Record;

    detail.push_str(" list_runs=");
    let mut open: Option<usize> = None;
    let mut end = 0;
    let mut separator = "";
    let mut runs = 0;
    for (index, record) in records.iter().enumerate() {
        if !matches!(record, Record::Draws(_)) {
            if let Some(start) = open.take() {
                let _ = write!(detail, "{separator}{start}:{end}");
                separator = ",";
                runs += 1;
            }
            continue;
        }
        open.get_or_insert(index);
        end = index + 1;
    }
    if let Some(start) = open {
        let _ = write!(detail, "{separator}{start}:{end}");
        runs += 1;
    }
    if runs == 0 {
        detail.push('-');
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_row_reports_how_many_lists_replayed_and_how_many_were_built() {
        let before = RuntimeStats::default();
        let after = RuntimeStats {
            lists_replayed: 2441,
            lists_built: 3,
            draws_replayed: 2441,
            ..RuntimeStats::default()
        };
        let row = offer_detail(&BuildMetrics::default(), before, after, BuildKind::Ordinary);
        for field in [
            "lists_replayed=2441",
            "lists_built=3",
            "draws_replayed=2441",
        ] {
            assert!(
                row.split_whitespace().any(|word| word == field),
                "missing {field}: {row}"
            );
        }
    }

    #[test]
    fn list_times_stay_nested_in_the_plan_and_keep_nanosecond_precision() {
        use std::time::Duration;

        let metrics = BuildMetrics::default();
        metrics.plan.set(Duration::from_millis(9));
        metrics.pack_constants.set(Duration::from_millis(2));
        metrics
            .renderer_list_plan_ns
            .set(Duration::from_nanos(1234));
        metrics.mesh_list_plan_ns.set(Duration::from_nanos(5678));
        metrics.renderer_list_plan_calls.set(3);
        metrics.mesh_list_plan_calls.set(1);
        let stats = RuntimeStats::default();
        let row = offer_detail(&metrics, stats, stats, BuildKind::Sync);
        for field in [
            "offscreen_offer_plan=0.007000",
            "offscreen_offer_pack_constants=0.002000",
            "renderer_list_plan_ns=1234",
            "mesh_list_plan_ns=5678",
            "renderer_list_plan_calls=3",
            "mesh_list_plan_calls=1",
        ] {
            assert!(row.split_whitespace().any(|word| word == field), "{row}");
        }
    }

    #[test]
    fn the_row_reports_records_and_draws_planned_from_the_build_metrics() {
        let metrics = BuildMetrics::default();
        metrics.records_planned.set(5);
        metrics.records_reused.set(2);
        metrics.draws_planned.set(9);
        let row = offer_detail(
            &metrics,
            RuntimeStats::default(),
            RuntimeStats::default(),
            BuildKind::Ordinary,
        );
        for field in [
            "records_planned=5",
            "records_reused=2",
            "draws_planned=9",
            "renderer_list_plan_ns=0",
            "mesh_list_plan_ns=0",
            "renderer_list_plan_calls=0",
            "mesh_list_plan_calls=0",
        ] {
            assert!(
                row.split_whitespace().any(|word| word == field),
                "missing {field}: {row}"
            );
        }
    }
}

#[cfg(test)]
mod replay_metrics_test {
    use super::*;

    #[test]
    fn replay_metrics_appends_unsigned_zero_fields_to_an_empty_ordinary_offer() {
        let stats = RuntimeStats::default();
        let row = offer_detail(&BuildMetrics::default(), stats, stats, BuildKind::Ordinary);
        assert!(row.ends_with("replay_sync=0 replay_eligible=0 replay_disabled=0 replay_missing_none=0 replay_missing_ordinary=0 replay_missing_sync=0 replay_effects=0 replay_effects_imports=0 replay_effects_tracker=0 replay_effects_constants=0 replay_stamp_list=0 replay_stamp_list_shape=0 replay_stamp_list_draws=0 replay_stamp_list_values=0 replay_stamp_globals=0 replay_stamp_globals_reads=0 replay_stamp_globals_rest=0 replay_stamp_globals_no_plan=0 replay_stamp_globals_repack=0 replay_stamp_globals_effects=0 replay_global_diffs=0 replay_stamp_state_names=0 replay_stamp_record=0 replay_stamp_draws=0 replay_stamp_world=0 replay_repacked=0"), "{row}");
    }
}
