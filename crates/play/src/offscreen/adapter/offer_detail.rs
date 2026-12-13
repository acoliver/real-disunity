//! The `offscreen_build_metrics` row of the update report: where one build spent its time and what
//! it reused.

use worldrunner_render_program::runtime::RuntimeStats;
use worldrunner_render_program::unity::offscreen::BuildMetrics;

/// The row for a build measured by `metrics`, with the runtime counters before and after it.
pub(super) fn offer_detail(
    metrics: &BuildMetrics,
    before: RuntimeStats,
    after: RuntimeStats,
) -> String {
    format!(
        "offscreen_offer_targets={:.6} offscreen_offer_plan={:.6} offscreen_offer_pack_constants={:.6} offscreen_offer_upload={:.6} offscreen_offer_finish={:.6} blocks_packed={} blocks_reused={} plans_selected={} plans_reused={} lists_replayed={} lists_built={} draws_replayed={} records_planned={} records_reused={} draws_planned={} descriptions_rebuilt={} descriptions_reused={} pipelines_built={} pipeline_hit={}",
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
    )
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
        let row = offer_detail(&BuildMetrics::default(), before, after);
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
    fn the_row_reports_records_and_draws_planned_from_the_build_metrics() {
        let metrics = BuildMetrics::default();
        metrics.records_planned.set(5);
        metrics.records_reused.set(2);
        metrics.draws_planned.set(9);
        let row = offer_detail(&metrics, RuntimeStats::default(), RuntimeStats::default());
        for field in ["records_planned=5", "records_reused=2", "draws_planned=9"] {
            assert!(
                row.split_whitespace().any(|word| word == field),
                "missing {field}: {row}"
            );
        }
    }
}
