//! Records opt-in update phase spans through the shared CPU profiler.
pub(crate) use worldrunner_scene_viewer::cpu_profile::CpuProfile as Profile;

pub(crate) fn renderer_phase(stage: &'static str, elapsed: std::time::Duration) {
    Profile::detail(stage, || format!("measured_ns={}", elapsed.as_nanos()));
}
