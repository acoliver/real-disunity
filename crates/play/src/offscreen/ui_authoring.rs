//! Insert atlas draws at consumed camera UI requests without changing host work ordinals.

use std::collections::BTreeMap;

use worldrunner_world_simulation::ComponentHandle;
use worldrunner_world_simulation::graphics::{OffscreenWork, TargetRef};

use super::frame::Mapper;
use super::ui_frame::{UiFrame, atlas_id};

/// The UGUI portion of the managed UISubset flags. Low-level UI alone owns no canvas spans.
const UGUI: i32 = 1;

pub(super) struct UiSchedule<'a> {
    ui: Option<&'a UiFrame>,
    drawn: BTreeMap<ComponentHandle, usize>,
    cleared: bool,
}

impl<'a> UiSchedule<'a> {
    pub(super) fn new(ui: Option<&'a UiFrame>) -> Self {
        Self {
            ui,
            drawn: BTreeMap::new(),
            cleared: false,
        }
    }

    pub(super) fn camera(
        &mut self,
        mapper: &mut Mapper<'_>,
        camera: ComponentHandle,
        subset: i32,
        at: usize,
    ) -> Result<(), String> {
        if subset & UGUI == 0 {
            return Ok(());
        }
        let Some(draws) = self.ui.and_then(|ui| ui.draws(Some(camera))) else {
            return Ok(());
        };
        if let Some(first) = self.drawn.insert(camera, at) {
            return Err(format!(
                "ambiguous UI placement for camera {camera:?}: requests at host work {first} and {at}"
            ));
        }
        self.append(mapper, draws, at);
        Ok(())
    }

    pub(super) fn tail(&mut self, mapper: &mut Mapper<'_>, end: usize) -> Result<(), String> {
        if let Some(ui) = self.ui {
            if let Some(camera) = ui.owners().find(|key| !self.drawn.contains_key(key)) {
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
