//! Place final camera canvases at their last matching ordinary list.

use std::collections::BTreeMap;
use std::sync::Arc;

use worldrunner_render_program::ids::TextureId;
use worldrunner_render_program::unity::offscreen::frame::{GlobalState, Record};
use worldrunner_world_simulation::ComponentHandle;
use worldrunner_world_simulation::graphics::{OffscreenWork, RendererListDesc, TargetRef};

use super::frame::Mapper;
use super::ui_frame::{AtlasRun, UiFrame, atlas_id, scratch_id};

#[derive(Clone, Copy)]
struct ListFilter {
    camera: ComponentHandle,
    culling_mask: u32,
    queue_min: i32,
    queue_max: i32,
}

impl ListFilter {
    fn admits(self, camera: ComponentHandle, layer: u8, queue: i32) -> bool {
        self.camera == camera
            && 1_u32
                .checked_shl(u32::from(layer))
                .is_some_and(|bit| self.culling_mask & bit != 0)
            && (self.queue_min..=self.queue_max).contains(&queue)
    }

    fn covers(self, earlier: Self) -> bool {
        self.camera == earlier.camera
            && self.culling_mask & earlier.culling_mask == earlier.culling_mask
            && self.queue_min <= earlier.queue_min
            && self.queue_max >= earlier.queue_max
    }
}

#[derive(Default, Clone)]
struct ListMetadata {
    culls: BTreeMap<u64, (ComponentHandle, u32)>,
    lists: BTreeMap<u64, ListFilter>,
}

impl ListMetadata {
    fn draws(&mut self, work: &[OffscreenWork]) -> BTreeMap<usize, ListFilter> {
        work.iter()
            .enumerate()
            .filter_map(|(at, work)| self.observe(work).map(|filter| (at, filter)))
            .collect()
    }

    fn observe(&mut self, work: &OffscreenWork) -> Option<ListFilter> {
        match work {
            OffscreenWork::Cull {
                id,
                camera,
                culling_mask,
                ..
            } => {
                self.culls.insert(*id, (*camera, *culling_mask));
            }
            OffscreenWork::CreateRendererList { id, desc } => {
                self.lists.remove(id);
                if let RendererListDesc::Draw {
                    cull,
                    queue_min,
                    queue_max,
                    ..
                } = desc
                    && let Some(&(camera, culling_mask)) = self.culls.get(cull)
                {
                    self.lists.insert(
                        *id,
                        ListFilter {
                            camera,
                            culling_mask,
                            queue_min: *queue_min,
                            queue_max: *queue_max,
                        },
                    );
                }
            }
            OffscreenWork::DrawRendererList { list } => return self.lists.get(list).copied(),
            _ => {}
        }
        None
    }
}

#[derive(Default, Clone)]
pub(crate) struct UiProgress {
    metadata: ListMetadata,
    draws: BTreeMap<usize, DrainedDraw>,
    work_count: usize,
    next_texture: u64,
    overlay: Option<DrainedOverlay>,
}

#[derive(Clone)]
struct DrainedDraw {
    filter: ListFilter,
    globals: Arc<GlobalState>,
}

#[derive(Clone)]
struct DrainedOverlay {
    globals: Arc<GlobalState>,
}

impl UiProgress {
    fn plan_prefix(&mut self, work: &[OffscreenWork]) -> BTreeMap<usize, ListFilter> {
        let mut possible = BTreeMap::<_, ListFilter>::new();
        // A candidate completely covered by a later draw cannot place any final canvas.
        for (at, filter) in self.metadata.draws(work).into_iter().rev() {
            if !possible.values().any(|later| later.covers(filter)) {
                self.draws
                    .retain(|_, earlier| !filter.covers(earlier.filter));
                possible.insert(at, filter);
            }
        }
        possible
    }

    pub(crate) fn has_draws(&self) -> bool {
        !self.draws.is_empty() || self.overlay.is_some()
    }

    #[cfg(test)]
    pub(super) fn global_revisions(&self) -> impl Iterator<Item = u64> + '_ {
        self.draws.values().map(|draw| draw.globals.revision)
    }

    pub(super) fn textures(&self) -> impl Iterator<Item = TextureId> + '_ {
        self.draws
            .values()
            .map(|draw| &draw.globals)
            .chain(self.overlay.iter().map(|draw| &draw.globals))
            .flat_map(|globals| globals.values.textures.values().map(|input| input.texture))
    }
}

pub(crate) enum UiBatch<'a> {
    Whole,
    Prefix(&'a mut UiProgress),
    Final(&'a UiProgress),
}

impl UiBatch<'_> {
    pub(super) fn progress(&self) -> Option<&UiProgress> {
        match self {
            Self::Whole => None,
            Self::Prefix(progress) => Some(progress),
            Self::Final(progress) => Some(progress),
        }
    }
}

pub(super) struct UiSchedule<'a> {
    batch: UiBatch<'a>,
    ui: Option<&'a UiFrame>,
    draws: BTreeMap<usize, Vec<&'a AtlasRun>>,
    drained: BTreeMap<usize, Vec<&'a AtlasRun>>,
    capture: BTreeMap<usize, ListFilter>,
    overlay_capture: Option<usize>,
    overlay_drained: Vec<&'a AtlasRun>,
    cleared: bool,
}

impl<'a> UiSchedule<'a> {
    pub(super) fn new(
        ui: Option<&'a UiFrame>,
        mut batch: UiBatch<'a>,
        mapper: &Mapper<'_>,
    ) -> Result<Self, String> {
        let work = &mapper.snapshot.work;
        let is_prefix = matches!(&batch, UiBatch::Prefix(_));
        let capture = if let UiBatch::Prefix(progress) = &mut batch {
            progress.plan_prefix(work)
        } else {
            BTreeMap::new()
        };
        let mut schedule = Self {
            batch,
            ui,
            draws: BTreeMap::new(),
            drained: BTreeMap::new(),
            capture,
            overlay_capture: if is_prefix {
                work.iter()
                    .rposition(|item| matches!(item, OffscreenWork::DrawUiOverlay))
            } else {
                None
            },
            overlay_drained: Vec::new(),
            cleared: false,
        };
        if !matches!(schedule.batch, UiBatch::Prefix(_))
            && let Some(ui) = ui
        {
            schedule.plan(ui, mapper)?;
        }
        Ok(schedule)
    }

    fn plan(&mut self, ui: &'a UiFrame, mapper: &Mapper<'_>) -> Result<(), String> {
        let work = &mapper.snapshot.work;
        let prior = self.batch.progress();
        let mut metadata = prior.map_or_else(ListMetadata::default, |p| p.metadata.clone());
        let lists = metadata.draws(work);
        let overlay_at = work
            .iter()
            .rposition(|item| matches!(item, OffscreenWork::DrawUiOverlay));
        for run in &ui.runs {
            let Some(owner) = run.owner else {
                if let Some(at) = overlay_at {
                    self.draws.entry(at).or_default().push(run);
                } else if prior.is_some_and(|progress| progress.overlay.is_some()) {
                    self.overlay_drained.push(run);
                } else {
                    self.draws.entry(work.len()).or_default().push(run);
                }
                continue;
            };
            let queue = mapper.material_queue(run.material);
            let matches = |filter: ListFilter| {
                queue.is_some_and(|queue| filter.admits(owner.camera, owner.layer, queue))
            };
            if let Some((&at, _)) = lists.iter().rev().find(|(_, filter)| matches(**filter)) {
                self.draws.entry(at).or_default().push(run);
            } else if let Some((&at, _)) = prior.and_then(|progress| {
                progress
                    .draws
                    .iter()
                    .rev()
                    .find(|(_, draw)| matches(draw.filter))
            }) {
                self.drained.entry(at).or_default().push(run);
            } else {
                let camera = owner.camera;
                let end = work.len() + prior.map_or(0, |progress| progress.work_count);
                return Err(format!(
                    "missing UI placement for camera {camera:?}: no matching renderer list draw for canvas layer {} and material {:?} in host work 0..{end}",
                    owner.layer, run.material
                ));
            }
        }
        Ok(())
    }

    pub(super) fn before_work(&mut self, mapper: &mut Mapper<'_>) {
        let (UiBatch::Final(prior), Some(ui)) = (&self.batch, self.ui) else {
            return;
        };
        let prior = *prior;
        if self.drained.is_empty() && self.overlay_drained.is_empty() {
            return;
        }
        let live = mapper.global_state();
        for (at, runs) in std::mem::take(&mut self.drained) {
            mapper
                .frame
                .records
                .push(Record::Globals(Arc::clone(&prior.draws[&at].globals)));
            self.append(mapper, ui, &runs, 0);
        }
        if !self.overlay_drained.is_empty()
            && let Some(overlay) = &prior.overlay
        {
            mapper
                .frame
                .records
                .push(Record::Globals(Arc::clone(&overlay.globals)));
            let runs = std::mem::take(&mut self.overlay_drained);
            self.append(mapper, ui, &runs, 0);
        }
        mapper.frame.records.push(Record::Globals(live));
    }

    pub(super) fn at(&mut self, mapper: &mut Mapper<'_>, at: usize) {
        if let (Some(draws), Some(ui)) = (self.draws.remove(&at), self.ui) {
            self.append(mapper, ui, &draws, at);
        }
        if let UiBatch::Prefix(progress) = &mut self.batch
            && self.overlay_capture == Some(at)
        {
            self.overlay_capture = None;
            let globals = Arc::new(mapper.freeze_ui_globals(&mut progress.next_texture));
            progress.overlay = Some(DrainedOverlay { globals });
        }
        if let (UiBatch::Prefix(progress), Some(filter)) =
            (&mut self.batch, self.capture.remove(&at))
        {
            let globals = Arc::new(mapper.freeze_ui_globals(&mut progress.next_texture));
            progress
                .draws
                .insert(at + progress.work_count, DrainedDraw { filter, globals });
        }
    }

    pub(super) fn finish(mut self, mapper: &mut Mapper<'_>, end: usize) {
        self.at(mapper, end);
        if let UiBatch::Prefix(progress) = self.batch {
            progress.work_count += end;
        }
    }

    fn append(&mut self, mapper: &mut Mapper<'_>, ui: &UiFrame, runs: &[&AtlasRun], at: usize) {
        let script = &mut mapper.script;
        let host = (
            script.target.take(),
            script.viewport.take(),
            script.camera.take(),
            std::mem::take(&mut script.raster),
        );
        mapper.map_work(
            at,
            &OffscreenWork::SetRenderTarget {
                color: vec![TargetRef::Render(atlas_id())],
                depth: None,
                mip: 0,
                face: -1,
                slice: -1,
            },
            None,
            None,
        );
        if !self.cleared {
            mapper.map_work(
                at,
                &OffscreenWork::ClearRenderTarget {
                    color: true,
                    depth: false,
                    stencil: false,
                    value: [0.; 4],
                    depth_value: 1.,
                    stencil_value: 0,
                },
                None,
                None,
            );
            // Clear the scratch depth and stencil once a frame, before the first batch,
            // so a mask's stencil survives across batches and never into the next frame.
            // Colour is left alone: each batch reseeds it from the atlas.
            mapper.map_work(
                at,
                &OffscreenWork::SetRenderTarget {
                    color: vec![TargetRef::Render(scratch_id())],
                    depth: None,
                    mip: 0,
                    face: -1,
                    slice: -1,
                },
                None,
                None,
            );
            mapper.map_work(
                at,
                &OffscreenWork::ClearRenderTarget {
                    color: false,
                    depth: true,
                    stencil: true,
                    value: [0.; 4],
                    depth_value: 1.,
                    stencil_value: 0,
                },
                None,
                None,
            );
            self.cleared = true;
        }
        for (work, owner) in ui.scratch_work(runs) {
            mapper.map_work(at, work, None, owner);
        }
        let script = &mut mapper.script;
        (script.target, script.viewport, script.camera, script.raster) = host;
    }
}
