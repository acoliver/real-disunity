//! Reports wall-time spans without adding nested measurements to update totals.
use std::time::Duration;
use worldrunner_scene_viewer::cpu_profile::CpuProfile;

pub(crate) use worldrunner_scene_viewer::cpu_profile::CpuProfile as Profile;

pub(crate) fn report(frame: u64, total: Duration, advance: Duration, profile: Option<CpuProfile>) {
    if let Some(profile) = profile {
        let (rows, dropped) = profile.finish();
        for row in rows {
            eprintln!(
                "[phase] f{} {} ns={} {}",
                row.frame,
                row.stage,
                row.duration.as_nanos(),
                row.detail.unwrap_or_default(),
            );
        }
        eprintln!(
            "[upd] f{frame} total_ns={} advance_ns={} dropped={dropped}",
            total.as_nanos(),
            advance.as_nanos(),
        );
    }
}
