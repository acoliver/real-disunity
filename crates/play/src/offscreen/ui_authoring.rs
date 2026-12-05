//! Insert atlas draws at consumed renderer lists without changing host work ordinals.

use std::collections::BTreeMap;

use worldrunner_world_simulation::ComponentHandle;
use worldrunner_world_simulation::graphics::{OffscreenWork, RendererListDesc, TargetRef};
use worldrunner_world_simulation::ui::presentation::CanvasCamera;

use super::frame::Mapper;
use super::ui_frame::{AtlasRun, UiFrame, atlas_id};

#[derive(Clone, Copy)]
struct ListDraw {
    at: usize,
    culling_mask: u32,
    queue_min: i32,
    queue_max: i32,
}

impl ListDraw {
    fn admits(self, layer: u8, queue: i32) -> bool {
        1_u32
            .checked_shl(u32::from(layer))
            .is_some_and(|bit| self.culling_mask & bit != 0)
            && (self.queue_min..=self.queue_max).contains(&queue)
    }

    fn priority(self) -> (bool, usize) {
        (self.queue_min > 2500, self.at)
    }
}

fn list_draws(work: &[OffscreenWork]) -> BTreeMap<ComponentHandle, Vec<ListDraw>> {
    let mut culls = BTreeMap::new();
    let mut lists = BTreeMap::new();
    let mut draws = BTreeMap::<_, Vec<_>>::new();
    for (at, work) in work.iter().enumerate() {
        match work {
            OffscreenWork::Cull {
                id,
                camera,
                culling_mask,
                ..
            } => {
                culls.insert(*id, (*camera, *culling_mask));
            }
            OffscreenWork::CreateRendererList {
                id,
                desc:
                    RendererListDesc::Draw {
                        cull,
                        queue_min,
                        queue_max,
                        ..
                    },
            } => {
                if let Some(&(camera, culling_mask)) = culls.get(cull) {
                    lists.insert(
                        *id,
                        (
                            camera,
                            ListDraw {
                                at,
                                culling_mask,
                                queue_min: *queue_min,
                                queue_max: *queue_max,
                            },
                        ),
                    );
                }
            }
            OffscreenWork::DrawRendererList { list } => {
                if let Some(&(camera, draw)) = lists.get(list) {
                    draws
                        .entry(camera)
                        .or_default()
                        .push(ListDraw { at, ..draw });
                }
            }
            _ => {}
        }
    }
    draws
}

pub(crate) fn draws_renderer_list(work: &OffscreenWork) -> bool {
    matches!(work, OffscreenWork::DrawRendererList { .. })
}

#[derive(Default, Clone)]
pub(crate) struct UiProgress {
    placed: BTreeMap<u64, Placement>,
    atlas: Option<[u32; 2]>,
    work_count: usize,
}

impl UiProgress {
    pub(crate) fn has_draws(&self) -> bool {
        !self.placed.is_empty()
    }
}

#[derive(Clone)]
struct Placement {
    at: usize,
    run: AtlasRun,
    generation: u64,
    transparent: bool,
}

pub(crate) enum UiBatch<'a> {
    Whole,
    Prefix(&'a mut UiProgress),
    Final(&'a UiProgress),
}

impl UiBatch<'_> {
    fn progress(&self) -> Option<&UiProgress> {
        match self {
            Self::Whole => None,
            Self::Prefix(progress) => Some(progress),
            Self::Final(progress) => Some(progress),
        }
    }
}

pub(super) struct UiSchedule<'a> {
    ui: Option<&'a UiFrame>,
    batch: UiBatch<'a>,
    draws: BTreeMap<usize, Vec<Scheduled<'a>>>,
    cleared: bool,
}

struct Scheduled<'a> {
    run: &'a AtlasRun,
    transparent: bool,
}

impl<'a> UiSchedule<'a> {
    pub(super) fn new(
        ui: Option<&'a UiFrame>,
        batch: UiBatch<'a>,
        mapper: &Mapper<'_>,
    ) -> Result<Self, String> {
        let progress = batch.progress();
        let cleared = progress.is_some_and(UiProgress::has_draws);
        if let Some(progress) = progress {
            validate_progress(ui, progress)?;
        }
        let mut schedule = Self {
            ui,
            batch,
            draws: BTreeMap::new(),
            cleared,
        };
        if let Some(ui) = ui {
            schedule.plan(ui, mapper)?;
        }
        Ok(schedule)
    }

    fn plan(&mut self, ui: &'a UiFrame, mapper: &Mapper<'_>) -> Result<(), String> {
        let work = &mapper.snapshot.work;
        let lists = if ui.runs.iter().any(|run| run.owner.is_some()) {
            list_draws(work)
        } else {
            BTreeMap::new()
        };
        let offset = self.offset();
        let prefix = matches!(self.batch, UiBatch::Prefix(_));
        for run in &ui.runs {
            let Some(owner) = run.owner else {
                if !prefix {
                    self.draws.entry(work.len()).or_default().push(Scheduled {
                        run,
                        transparent: false,
                    });
                }
                continue;
            };
            let found = matching_draw(mapper, lists.get(&owner.camera), run, owner.layer);
            let prior = self
                .batch
                .progress()
                .and_then(|progress| progress.placed.get(&run.mesh));
            if let Some(prior) = prior {
                check_committed(owner, prior, found, offset)?;
            } else if let Some(draw) = found {
                self.draws.entry(draw.at).or_default().push(Scheduled {
                    run,
                    transparent: draw.priority().0,
                });
            } else if !prefix {
                let camera = owner.camera;
                let end = work.len() + offset;
                return Err(format!(
                    "missing UI placement for camera {camera:?}: no matching renderer list draw for canvas layer {} and material {:?} in host work 0..{end}",
                    owner.layer, run.material
                ));
            }
        }
        Ok(())
    }

    fn offset(&self) -> usize {
        self.batch
            .progress()
            .map_or(0, |progress| progress.work_count)
    }

    pub(super) fn at(&mut self, mapper: &mut Mapper<'_>, at: usize) {
        let Some(draws) = self.draws.remove(&at) else {
            return;
        };
        let ordinal = at + self.offset();
        for Scheduled { run, transparent } in draws {
            self.append(mapper, &run.work, at);
            if let (UiBatch::Prefix(progress), Some(ui)) = (&mut self.batch, self.ui) {
                progress.atlas = Some(ui.atlas_size());
                progress.placed.insert(
                    run.mesh,
                    Placement {
                        at: ordinal,
                        run: run.clone(),
                        generation: ui.mesh_generation(run),
                        transparent,
                    },
                );
            }
        }
    }

    pub(super) fn finish(mut self, mapper: &mut Mapper<'_>, end: usize) {
        self.at(mapper, end);
        if let UiBatch::Prefix(progress) = self.batch {
            progress.work_count += end;
        }
    }

    fn append(&mut self, mapper: &mut Mapper<'_>, draws: &[OffscreenWork], at: usize) {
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
            );
            self.cleared = true;
        }
        for draw in draws {
            mapper.map_work(at, draw, None);
        }
        let script = &mut mapper.script;
        (script.target, script.viewport, script.camera, script.raster) = host;
    }
}

fn matching_draw(
    mapper: &Mapper<'_>,
    lists: Option<&Vec<ListDraw>>,
    run: &AtlasRun,
    layer: u8,
) -> Option<ListDraw> {
    let queue = mapper.material_queue(run.material)?;
    lists?
        .iter()
        .copied()
        .filter(|draw| draw.admits(layer, queue))
        .max_by_key(|draw| draw.priority())
}

fn validate_progress(ui: Option<&UiFrame>, progress: &UiProgress) -> Result<(), String> {
    for prior in progress.placed.values() {
        let compatible = ui.is_some_and(|ui| {
            Some(ui.atlas_size()) == progress.atlas
                && ui
                    .runs
                    .iter()
                    .find(|run| run.mesh == prior.run.mesh)
                    .is_some_and(|run| {
                        *run == prior.run && ui.mesh_generation(run) == prior.generation
                    })
        });
        if !compatible {
            let camera = prior
                .run
                .owner
                .expect("only camera runs are committed by a prefix")
                .camera;
            return Err(format!(
                "UI atlas layout changed for camera {camera:?} after its flush at host work {}",
                prior.at
            ));
        }
    }
    Ok(())
}

fn check_committed(
    owner: CanvasCamera,
    prior: &Placement,
    found: Option<ListDraw>,
    offset: usize,
) -> Result<(), String> {
    if let Some(later) = found.filter(|draw| draw.priority().0 || !prior.transparent) {
        let camera = owner.camera;
        let later = offset + later.at;
        return Err(format!(
            "ambiguous UI placement for camera {camera:?}: draw at host work {later} supersedes its committed flush at host work {}",
            prior.at
        ));
    }
    Ok(())
}
