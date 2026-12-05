//! The synchronous prefix of a player frame, including camera UI consumed by that prefix.

use std::cell::Cell;
use std::rc::Rc;
use std::time::Instant;

use worldrunner_disunity_runtime::{DisunityHost, GpuFlush};
use worldrunner_world_simulation::ui::UiTexture;

use super::{GpuWorkReport, PlayerGpu};
use crate::PlayError;
use crate::driver::FIRST_COVERAGE_TEXTURE;
use crate::offscreen::{
    Assets, FrameWork, OffscreenHost, UiBatch, UiFrame, UiProgress, draws_renderer_list,
};
use crate::player_ui::Screen;
use crate::player_ui_materials::GameMaterials;

impl PlayerGpu {
    /// Registers the flush handler for the current and subsequent worlds. A retained caller
    /// supplies a UI viewport; headless work only executes the host commands.
    pub fn install(&self, host: &mut DisunityHost, retained: bool) -> Result<(), PlayError> {
        let offscreen = Rc::clone(&self.offscreen);
        let report = Rc::clone(&self.report);
        let progress = Rc::clone(&self.flushed_ui);
        let screen = retained.then(|| Rc::clone(&self.screen_size));
        let max_texture = self.max_texture_side();
        host.set_gpu_flush(Box::new(move |flush| {
            let viewport = screen.as_deref().and_then(Cell::get);
            run(
                flush,
                &mut offscreen.borrow_mut(),
                &mut report.borrow_mut(),
                &mut progress.borrow_mut(),
                viewport.map(|size| Screen { size, max_texture }),
            )
        }))?;
        Ok(())
    }
}

fn run(
    flush: &mut GpuFlush<'_>,
    offscreen: &mut OffscreenHost,
    report: &mut GpuWorkReport,
    progress: &mut UiProgress,
    screen: Option<Screen>,
) -> Result<(), String> {
    let started = Instant::now();
    let outcome = execute(flush, offscreen, progress, screen);
    report.keep_traces(offscreen.take_traces());
    report.flushes += 1;
    report.flush_time += started.elapsed();
    report.peak_live_bytes = report.peak_live_bytes.max(offscreen.live_bytes());
    report.peak_runtime_bytes = offscreen.peak_bytes();
    let outcome = outcome.inspect_err(|message| {
        *report.errors.entry(message.clone()).or_default() += 1;
    })?;
    report.add(&outcome.report, "flush");
    report.buffers_written += outcome.writes.len();
    report.nonzero_values += outcome
        .writes
        .iter()
        .flat_map(|write| write.bytes.chunks_exact(4))
        .filter(|word| word.iter().any(|byte| *byte != 0))
        .count();
    outcome.apply(flush)
}

fn execute(
    flush: &mut GpuFlush<'_>,
    offscreen: &mut OffscreenHost,
    progress: &mut UiProgress,
    screen: Option<Screen>,
) -> Result<crate::offscreen::FlushOutcome, String> {
    if let Some(screen) = screen {
        flush
            .prepare_presentation(screen.size, FIRST_COVERAGE_TEXTURE)
            .map_err(|error| error.to_string())?;
    }
    let mut snapshot = flush.snapshot().map_err(|error| error.to_string())?;
    let Some(screen) = screen else {
        return offscreen
            .flush(&snapshot, flush)
            .map_err(|error| error.to_string());
    };
    let ui = if progress.has_draws() || snapshot.work.iter().any(draws_renderer_list) {
        prepare_ui(flush, screen)?
    } else {
        None
    };
    if let Some(ui) = &ui {
        ui.register(&mut snapshot);
    }
    let ui_assets = ui.as_ref().map(|ui| ui.assets(flush));
    let assets: &dyn Assets = ui_assets
        .as_ref()
        .map_or(flush as &dyn Assets, |assets| assets);
    // Publish the placements only when the prefix was accepted. Display consumes them once.
    let mut next = progress.clone();
    let work = FrameWork {
        snapshot: &snapshot,
        ui: ui.as_ref(),
        batch: UiBatch::Prefix(&mut next),
    };
    let outcome = offscreen
        .flush_work(work, assets)
        .map_err(|error| error.to_string())?;
    *progress = next;
    Ok(outcome)
}

fn prepare_ui(flush: &GpuFlush<'_>, screen: Screen) -> Result<Option<UiFrame>, String> {
    let mut plan = flush.ui_draws().map_err(|error| error.to_string())?;
    GameMaterials::default().admit(&mut plan, |message| eprintln!("{message}"));
    let mut stored = std::collections::BTreeMap::new();
    for id in crate::player_ui::graphic_textures(&plan) {
        if let std::collections::btree_map::Entry::Vacant(entry) = stored.entry(id) {
            let present = flush
                .has_player_texture(id)
                .map_err(|error| error.to_string())?;
            entry.insert(present);
        }
    }
    plan.draws.retain(|draw| !matches!(draw.texture, Some(UiTexture::Image(id)) if stored.get(&id) == Some(&false)));
    let layers = screen.layers(&plan);
    Ok(UiFrame::new(&plan, &layers, screen.size))
}
