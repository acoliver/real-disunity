//! Records opt-in update phase spans through the shared CPU profiler.
pub(crate) use worldrunner_scene_viewer::cpu_profile::CpuProfile as Profile;

/// Reports what this update's admissions and encodes did, then starts the next update's counts.
/// The viewer admits and encodes on the thread that owns the profile, so this thread's counts are
/// the update's. They are only taken while the profile records.
pub(crate) fn encode_counters() {
    Profile::detail("encode_counters", || {
        let stats = worldrunner_render_post::contracts::take_encode_stats();
        format!(
            concat!(
                "operations_validated={} operations_reused={} draws_validated={} ",
                "draws_fresh_checked={} draws_packet_reused={} draws_recorded={} ",
                "bundles_built={} bundles_executed={} passes_begun={} ",
                "draw_ops_fresh={} draw_ops_unremembered={} draw_ops_changed={}"
            ),
            stats.operations_validated,
            stats.operations_reused,
            stats.draws_validated,
            stats.draws_fresh_checked,
            stats.draws_packet_reused,
            stats.draws_recorded,
            stats.bundles_built,
            stats.bundles_executed,
            stats.passes_begun,
            stats.draw_ops_fresh,
            stats.draw_ops_unremembered,
            stats.draw_ops_changed,
        )
    });
}

pub(crate) fn renderer_phase(stage: &'static str, elapsed: std::time::Duration) {
    Profile::detail(stage, || format!("measured_ns={}", elapsed.as_nanos()));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_update_profile_reports_encode_counters_once_with_every_key_and_takes_them() {
        let profile = Profile::begin().unwrap();
        encode_counters();
        let (rows, dropped) = profile.finish();
        assert_eq!(dropped, 0);
        let mut groups = rows.iter().filter(|row| row.stage == "encode_counters");
        let detail = groups.next().unwrap().detail.as_deref().unwrap();
        assert!(groups.next().is_none());
        let keys: Vec<_> = detail
            .split(' ')
            .map(|field| field.split_once('=').unwrap().0)
            .collect();
        assert_eq!(
            keys,
            [
                "operations_validated",
                "operations_reused",
                "draws_validated",
                "draws_fresh_checked",
                "draws_packet_reused",
                "draws_recorded",
                "bundles_built",
                "bundles_executed",
                "passes_begun",
                "draw_ops_fresh",
                "draw_ops_unremembered",
                "draw_ops_changed",
            ]
        );
        assert!(
            detail.split(' ').all(|field| field
                .split_once('=')
                .unwrap()
                .1
                .parse::<usize>()
                .is_ok()),
            "{detail}"
        );
    }
}
