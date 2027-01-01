//! Extracts the native picture and its UI, meshes, and lights from one world observation.
use super::camera_data::presented_render_shadows_in;
use super::extraction::{ScreenCamera, WorldRenderPlan, extract_world_in};
use super::light_views::{LightView, extract_lights};
use super::mesh_objects::{MeshObject, extract_mesh_objects_in};
use crate::ui::{CanvasOrders, FontBook, PrepareTimes, PreparedUi};
use crate::{World, WorldError};
use std::{
    sync::Arc,
    time::{Duration, Instant},
};

/// Native contributions for a single frame, before host-side composition.
pub struct PresentationFrame {
    pub plan: WorldRenderPlan,
    pub ui: Arc<PreparedUi>,
    /// Immutable renderer payloads that unchanged frames can share.
    pub mesh_objects: Vec<Arc<MeshObject>>,
    pub lights: Vec<LightView>,
    pub render_shadows: Option<bool>,
}

/// Counts of causes observed by successful whole partition refreshes.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct UiRefreshCauses {
    pub hierarchy: u64,
    pub activity: u64,
    pub enabled: u64,
    pub rect: u64,
    pub transform: u64,
    pub render: u64,
    pub frame_inputs: u64,
    pub discovery: u64,
}

/// Work performed while refreshing canvas partitions in a profiled extraction.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct UiRefreshCounts {
    /// Distinct objects per successful patch. A failed patch contributes no objects.
    pub leaf_patches: u64,
    /// Whole partition refreshes, including fallbacks.
    pub whole_refreshes: u64,
    /// Whole refreshes caused by failed patches.
    pub fallbacks: u64,
    /// Each cause is counted once per refreshed partition. Multiple causes can be counted for one
    /// refresh, so their sum can exceed `whole_refreshes`.
    pub causes: UiRefreshCauses,
    pub nodes: u64,
    pub rectangles: u64,
    pub hidden_rectangles: u64,
    pub changed_rectangles: u64,
}

impl std::ops::AddAssign for UiRefreshCounts {
    fn add_assign(&mut self, other: Self) {
        self.leaf_patches += other.leaf_patches;
        self.whole_refreshes += other.whole_refreshes;
        self.fallbacks += other.fallbacks;
        self.causes.hierarchy += other.causes.hierarchy;
        self.causes.activity += other.causes.activity;
        self.causes.enabled += other.causes.enabled;
        self.causes.rect += other.causes.rect;
        self.causes.transform += other.causes.transform;
        self.causes.render += other.causes.render;
        self.causes.frame_inputs += other.causes.frame_inputs;
        self.causes.discovery += other.causes.discovery;
        self.nodes += other.nodes;
        self.rectangles += other.rectangles;
        self.hidden_rectangles += other.hidden_rectangles;
        self.changed_rectangles += other.changed_rectangles;
    }
}

/// Where [`extract_frame_timed`] spent its time, part by part.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct FrameTimings {
    /// The world render plan.
    pub world: Duration,
    /// The UI: canvas orders, layout and text.
    pub ui: Duration,
    /// The change sync inside `ui`.
    pub ui_sync: Duration,
    /// The partition refresh inside `ui`.
    pub ui_refresh: Duration,
    /// The layout of changed canvases inside `ui_refresh`.
    pub ui_layout: Duration,
    pub ui_remove_dependencies: Duration,
    pub ui_add_dependencies: Duration,
    pub ui_layout_dependencies: Duration,
    pub ui_owned_components: Duration,
    pub ui_ancestry: Duration,
    pub ui_refresh_clips: Duration,
    pub ui_uses_mask: Duration,
    pub ui_drop_previous_layout: Duration,
    pub ui_layout_inputs: Duration,
    pub ui_layout_resolve: Duration,
    pub ui_layout_rectangles: Duration,
    pub ui_layout_sort: Duration,
    pub ui_counting: Duration,
    /// The building of text and graphic rows inside `ui_refresh`.
    pub ui_rows: Duration,
    /// Work counted inside `ui_refresh`.
    pub ui_counts: UiRefreshCounts,
    /// UI canvas totals and rows refreshed during the extraction.
    pub ui_canvases: usize,
    pub ui_draws: usize,
    pub ui_changed: Vec<crate::ui::CanvasRefresh>,
    /// The assemble inside `ui`.
    pub ui_assemble: Duration,
    /// The mesh objects.
    pub meshes: Duration,
    /// The lights and the shadow switch.
    pub lights: Duration,
}

/// Runs `work` and adds its time to `slot` when there is one, so an unmeasured extraction reads
/// no clock.
fn timed<T>(slot: Option<&mut Duration>, work: impl FnOnce() -> T) -> T {
    let Some(slot) = slot else { return work() };
    let started = Instant::now();
    let result = work();
    *slot += started.elapsed();
    result
}

/// Extracts all contributions with the same screen camera and viewport.
pub fn extract_frame(
    world: &mut World,
    fonts: &FontBook,
    viewport: [u32; 2],
) -> Result<PresentationFrame, WorldError> {
    extract_frame_timed(world, fonts, viewport, None)
}

/// [`extract_frame`], adding the time of each part to `timings` when given.
pub fn extract_frame_timed(
    world: &mut World,
    fonts: &FontBook,
    viewport: [u32; 2],
    mut timings: Option<&mut FrameTimings>,
) -> Result<PresentationFrame, WorldError> {
    world.with_ui_orders(|world, orders| {
        let screen = ScreenCamera::new(world);
        let plan = timed(timings.as_mut().map(|t| &mut t.world), || {
            extract_world_in(&screen, viewport)
        })?;
        let ui = prepare_ui(
            world,
            orders,
            &screen,
            fonts,
            viewport,
            timings.as_deref_mut(),
        )?;
        let mesh_objects = timed(timings.as_mut().map(|t| &mut t.meshes), || {
            extract_mesh_objects_in(&screen)
        })?;
        let (lights, render_shadows) = timed(timings.as_mut().map(|t| &mut t.lights), || {
            Ok::<_, WorldError>((
                extract_lights(world)?,
                presented_render_shadows_in(&screen)?,
            ))
        })?;
        Ok(PresentationFrame {
            plan,
            ui,
            mesh_objects,
            lights,
            render_shadows,
        })
    })
}

/// Prepares just the UI with the same screen camera selection [`extract_frame`] uses, for a
/// frame whose world picture the host already holds.
#[cfg(feature = "ui")]
pub fn extract_ui_frame(
    world: &mut World,
    fonts: &FontBook,
    viewport: [u32; 2],
) -> Result<Arc<PreparedUi>, WorldError> {
    extract_ui_frame_timed(world, fonts, viewport, None)
}

/// [`extract_ui_frame`], adding the time of the UI prepare and of its phases to `timings` when
/// given.
#[cfg(feature = "ui")]
pub fn extract_ui_frame_timed(
    world: &mut World,
    fonts: &FontBook,
    viewport: [u32; 2],
    timings: Option<&mut FrameTimings>,
) -> Result<Arc<PreparedUi>, WorldError> {
    world.with_ui_orders(|world, orders| {
        let screen = ScreenCamera::new(world);
        prepare_ui(world, orders, &screen, fonts, viewport, timings)
    })
}

/// Prepares the UI against the screen camera, adding its time to `timings.ui` and the time of
/// each prepare phase to the phase slots.
fn prepare_ui(
    world: &World,
    orders: &mut CanvasOrders,
    screen: &ScreenCamera<'_>,
    fonts: &FontBook,
    viewport: [u32; 2],
    mut timings: Option<&mut FrameTimings>,
) -> Result<Arc<PreparedUi>, WorldError> {
    let mut phases = timings.is_some().then(PrepareTimes::default);
    let ui = timed(timings.as_mut().map(|t| &mut t.ui), || {
        orders.prepare(
            world,
            phases.as_mut(),
            fonts,
            viewport,
            screen.selected()?.map(|selected| selected.camera),
        )
    })?;
    if let (Some(timings), Some(phases)) = (timings, phases) {
        apply_prepare_times(timings, phases);
    }
    Ok(ui)
}

fn apply_prepare_times(timings: &mut FrameTimings, phases: PrepareTimes) {
    timings.ui_sync += phases.sync;
    timings.ui_refresh += phases.refresh;
    timings.ui_layout += phases.parts.layout;
    timings.ui_remove_dependencies += phases.parts.remove_dependencies;
    timings.ui_add_dependencies += phases.parts.add_dependencies;
    timings.ui_layout_dependencies += phases.parts.layout_dependencies;
    timings.ui_owned_components += phases.parts.owned_components;
    timings.ui_ancestry += phases.parts.ancestry;
    timings.ui_refresh_clips += phases.parts.refresh_clips;
    timings.ui_uses_mask += phases.parts.uses_mask;
    timings.ui_drop_previous_layout += phases.parts.drop_previous_layout;
    timings.ui_layout_inputs += phases.parts.layout_inputs;
    timings.ui_layout_resolve += phases.parts.layout_resolve;
    timings.ui_layout_rectangles += phases.parts.layout_rectangles;
    timings.ui_layout_sort += phases.parts.layout_sort;
    timings.ui_counting += phases.parts.counting;
    timings.ui_rows += phases.parts.rows;
    timings.ui_counts += phases.counts;
    timings.ui_assemble += phases.assemble;
    timings.ui_canvases = phases.canvas_count;
    timings.ui_draws = phases.draw_count;
    timings.ui_changed = phases.changed;
}

#[cfg(test)]
#[path = "frame_tests.rs"]
mod tests;
