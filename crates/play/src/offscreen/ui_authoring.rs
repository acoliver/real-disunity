//! Insert atlas draws at consumed camera UI requests without changing host work ordinals.

use std::collections::BTreeMap;

use worldrunner_world_simulation::ComponentHandle;
use worldrunner_world_simulation::graphics::{OffscreenWork, TargetRef};

use super::frame::Mapper;
use super::ui_frame::{UiFrame, atlas_id};

/// The `UGUI` portion of the managed `UISubset` flags. Low-level UI alone owns no canvas spans.
const UGUI: i32 = 1;

pub(crate) fn requests_canvas(work: &OffscreenWork) -> bool {
    matches!(work, OffscreenWork::DrawCameraUi { subset, .. } if subset & UGUI != 0)
}

#[derive(Default, Clone)]
pub(crate) struct UiProgress {
    placed: BTreeMap<ComponentHandle, Placement>,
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
    work: Vec<OffscreenWork>,
    meshes: Vec<u64>,
}

pub(crate) enum UiBatch<'a> {
    Whole,
    Prefix(&'a mut UiProgress),
    Final(&'a UiProgress),
}

pub(super) struct UiSchedule<'a> {
    ui: Option<&'a UiFrame>,
    batch: UiBatch<'a>,
    placed: BTreeMap<ComponentHandle, usize>,
    cleared: bool,
}

impl<'a> UiSchedule<'a> {
    pub(super) fn new(ui: Option<&'a UiFrame>, batch: UiBatch<'a>) -> Result<Self, String> {
        let progress = match &batch {
            UiBatch::Whole => None,
            UiBatch::Prefix(progress) => Some(&**progress),
            UiBatch::Final(progress) => Some(*progress),
        };
        let mut placed = BTreeMap::new();
        if let Some(progress) = progress {
            for (&camera, prior) in &progress.placed {
                let compatible = ui.is_some_and(|ui| {
                    Some(ui.atlas_size()) == progress.atlas
                        && ui.draws(Some(camera)) == Some(prior.work.as_slice())
                        && ui
                            .mesh_generations(&prior.work)
                            .eq(prior.meshes.iter().copied())
                });
                if !compatible {
                    return Err(format!(
                        "UI atlas layout changed for camera {camera:?} after its flush at host work {}",
                        prior.at
                    ));
                }
                placed.insert(camera, prior.at);
            }
        }
        Ok(Self {
            ui,
            batch,
            cleared: !placed.is_empty(),
            placed,
        })
    }

    fn offset(&self) -> usize {
        match &self.batch {
            UiBatch::Whole => 0,
            UiBatch::Prefix(progress) => progress.work_count,
            UiBatch::Final(progress) => progress.work_count,
        }
    }

    pub(super) fn camera(
        &mut self,
        mapper: &mut Mapper<'_>,
        camera: ComponentHandle,
        at: usize,
    ) -> Result<(), String> {
        let Some(draws) = self.ui.and_then(|ui| ui.draws(Some(camera))) else {
            return Ok(());
        };
        let ordinal = at + self.offset();
        if let Some(first) = self.placed.insert(camera, ordinal) {
            return Err(format!(
                "ambiguous UI placement for camera {camera:?}: requests at host work {first} and {ordinal}"
            ));
        }
        self.append(mapper, draws, at);
        if let (UiBatch::Prefix(progress), Some(ui)) = (&mut self.batch, self.ui) {
            progress.atlas = Some(ui.atlas_size());
            progress.placed.insert(
                camera,
                Placement {
                    at: ordinal,
                    work: draws.to_vec(),
                    meshes: ui.mesh_generations(draws).collect(),
                },
            );
        }
        Ok(())
    }

    pub(super) fn finish(mut self, mapper: &mut Mapper<'_>, end: usize) -> Result<(), String> {
        if let UiBatch::Prefix(progress) = self.batch {
            progress.work_count += end;
            return Ok(());
        }
        if let Some(ui) = self.ui {
            if let Some(camera) = ui.owners().find(|key| !self.placed.contains_key(key)) {
                let end = end + self.offset();
                return Err(format!(
                    "missing UI placement for camera {camera:?}: no UGUI draw request in host work 0..{end}"
                ));
            }
            if let Some(draws) = ui.draws(None) {
                self.append(mapper, draws, end);
            }
        }
        Ok(())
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
