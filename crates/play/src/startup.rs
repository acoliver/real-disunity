//! Monotonic wall spans for a built-player launch.

use std::time::{Duration, Instant};

use worldrunner_disunity_runtime::{DisunityHost, HostError, ManagedHostConfig};

use crate::gpu_player::PlayerGpu;

pub(crate) fn report(stage: &str, elapsed: Duration) {
    eprintln!("[startup] {stage} {:.3} ms", elapsed.as_secs_f64() * 1000.0);
}

/// Runs `work` and reports its elapsed wall time.
pub fn measure<T>(stage: &str, work: impl FnOnce() -> T) -> T {
    let start = Instant::now();
    let result = work();
    report(stage, start.elapsed());
    result
}

pub(crate) fn boot(config: &ManagedHostConfig) -> Result<DisunityHost, HostError> {
    let started = Instant::now();
    let host = DisunityHost::boot(config)?;
    let [hostfxr, binding] = host.boot_times();
    report("hostfxr", hostfxr);
    report("bridge_binding", binding);
    report("boot", started.elapsed());
    Ok(host)
}

pub(crate) fn f30(origin: Option<Instant>) {
    if let Some(origin) = origin {
        report("f30", origin.elapsed());
    }
}

pub(crate) fn before_update(gpu: &PlayerGpu, origin: Option<Instant>) {
    let [decode, modules, pipelines] = gpu.startup_shader_times();
    report("shader_decode", decode);
    report("shader_modules", modules);
    report("shader_pipelines", pipelines);
    if let Some(origin) = origin {
        report("pre_first_update", origin.elapsed());
    }
}

pub(crate) fn first_dispatch(host: &DisunityHost) {
    if let Some(elapsed) = host.first_dispatch_time() {
        report("first_dispatch", elapsed);
    }
}
