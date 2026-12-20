//! Cold resource planning timing harness: plans Old World's resources from scratch and
//! writes the serialized catalog, mirroring the player's `resource_catalog` call.
//!
//! Run in release mode with a DATA directory and a layouts file produced for the same
//! player, e.g. the one `crates/play` writes beside the plan:
//! `cargo run --release --example cold_resource_plan -- <data> <layouts.json> <out>`
//! The output directory receives `catalog.json` (the serialized `ResourcesPlan`), and the
//! plan writes its sidecars under `<out>/resources` and `<out>/prefabs`.

use std::{env, fs, path::PathBuf, time::Instant};

use worldrunner_unity_import::{
    plan_io::PlanIo, player_resources::plan_player_resources_with_io,
    script_layouts::parse_script_layouts,
};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut args = env::args().skip(1);
    let data = PathBuf::from(
        args.next()
            .ok_or("usage: cold_resource_plan <data> <layouts.json> <out>")?,
    );
    let layouts_path = PathBuf::from(
        args.next()
            .ok_or("usage: cold_resource_plan <data> <layouts.json> <out>")?,
    );
    let out = PathBuf::from(
        args.next()
            .ok_or("usage: cold_resource_plan <data> <layouts.json> <out>")?,
    );
    let json = fs::read_to_string(&layouts_path)?;
    let layouts = parse_script_layouts(&json)?;
    let io = PlanIo::default();
    let started = Instant::now();
    let plan = plan_player_resources_with_io(&data, &layouts, &out, &io)?;
    // `phase_wall` is the honest wall clock of the plan call. `resource_plan` subtracts the
    // writes total, which sums every encoder thread, so it is not a wall time once writes overlap.
    let phase_wall = started.elapsed();
    let elapsed = phase_wall.saturating_sub(io.writes());
    let bytes = serde_json::to_vec(&plan)?;
    fs::create_dir_all(&out)?;
    fs::write(out.join("catalog.json"), &bytes)?;
    if let Some((peak_live, peak_by_class, peak_in_flight)) = io.decode_peak_report() {
        eprintln!(
            "[cold] decode-ahead peak live decoded bytes {peak_live} (peak in_flight {peak_in_flight}) by class: {}",
            peak_by_class
                .iter()
                .map(|(class, bytes)| format!("{class} {bytes}"))
                .collect::<Vec<_>>()
                .join(", ")
        );
    }
    for (class, count, total_ms, max_ms, wait_ms, max_wait_ms) in io.class_busy() {
        eprintln!(
            "[cold] admitter class {class}: count {count}, own-work total {total_ms:.3} ms, own-work max {max_ms:.3} ms, wait total {wait_ms:.3} ms, wait max {max_wait_ms:.3} ms"
        );
    }
    eprintln!(
        "[cold] phase_wall {:.3} ms; resource_plan {:.3} ms (read {:.3} ms, decode {:.3} ms, writes {:.3} ms, admitter own-work {:.3} ms, admitter wait {:.3} ms): {} entries, {} assets",
        phase_wall.as_secs_f64() * 1000.0,
        elapsed.as_secs_f64() * 1000.0,
        io.reads().as_secs_f64() * 1000.0,
        io.decodes().as_secs_f64() * 1000.0,
        io.writes().as_secs_f64() * 1000.0,
        io.admitter_busy().as_secs_f64() * 1000.0,
        io.admitter_wait().as_secs_f64() * 1000.0,
        plan.entries.len(),
        plan.assets.len(),
    );
    Ok(())
}
