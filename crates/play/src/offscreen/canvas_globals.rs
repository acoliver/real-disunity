//! Camera-canvas shader globals, scoped to their atlas draws.
use std::collections::BTreeMap;
use std::sync::Arc;

use worldrunner_render_program::unity::offscreen::frame::{GlobalState, OffscreenFrame, Record};
use worldrunner_world_simulation::ComponentHandle;
use worldrunner_world_simulation::graphics::{GraphicsSnapshot, OffscreenWork};

use super::UiFrame;

/// A snapshot with its optional joined atlas work. Only generated atlas meshes have camera keys.
#[derive(Clone, Copy)]
pub(crate) struct FrameWork<'a> {
    pub(crate) snapshot: &'a GraphicsSnapshot,
    pub(crate) ui: Option<&'a UiFrame>,
}

impl<'a> From<&'a GraphicsSnapshot> for FrameWork<'a> {
    fn from(snapshot: &'a GraphicsSnapshot) -> Self {
        Self { snapshot, ui: None }
    }
}

pub(super) struct CanvasGlobals<'a> {
    ui: &'a UiFrame,
    camera: Option<ComponentHandle>,
    live: Arc<GlobalState>,
    last_draw: BTreeMap<ComponentHandle, Option<Arc<GlobalState>>>,
}

impl<'a> CanvasGlobals<'a> {
    pub(super) fn new(ui: Option<&'a UiFrame>, frame: &OffscreenFrame) -> Option<Self> {
        let ui = ui.filter(|ui| !ui.cameras.is_empty())?;
        let live = Arc::new(GlobalState {
            values: frame.globals.clone(),
            keywords: frame.global_keywords.clone(),
        });
        Some(Self {
            ui,
            camera: None,
            live,
            last_draw: ui.cameras.values().map(|camera| (*camera, None)).collect(),
        })
    }

    pub(super) fn set_live(&mut self, record: &Record) {
        if let Record::Globals(state) = record {
            self.live = Arc::clone(state);
        }
    }

    /// A `CameraRender` names its own camera. Scripted draws inherit the preceding camera setup.
    /// The atlas does neither: its meshes carry the world camera they need to sample.
    fn observe(&mut self, work: &OffscreenWork, records: &[Record]) {
        if let OffscreenWork::SetupCamera { camera, .. } = work {
            self.camera = Some(*camera);
        }
        let camera = match work {
            OffscreenWork::CameraRender { camera, .. } => Some(*camera),
            _ => self.camera,
        };
        if let Some(last) = camera.and_then(|camera| self.last_draw.get_mut(&camera))
            && records.iter().any(is_draw)
        {
            *last = Some(Arc::clone(&self.live));
        }
    }

    pub(super) fn scope(
        &mut self,
        work: &OffscreenWork,
        records: &[Record],
    ) -> Option<[Record; 2]> {
        if let OffscreenWork::DrawMesh { mesh, submesh, .. } = work
            && self.ui.draws_mesh(*mesh)
        {
            return (!records.is_empty())
                .then(|| self.override_for(*mesh, *submesh))
                .flatten();
        }
        self.observe(work, records);
        None
    }

    fn override_for(&self, mesh: u64, submesh: u32) -> Option<[Record; 2]> {
        let camera = self.ui.cameras.get(&(mesh, submesh))?;
        let at_draw = self.last_draw.get(camera)?.as_ref()?;
        (!Arc::ptr_eq(at_draw, &self.live)).then(|| {
            [
                Record::Globals(Arc::clone(at_draw)),
                Record::Globals(Arc::clone(&self.live)),
            ]
        })
    }
}

fn is_draw(record: &Record) -> bool {
    matches!(
        record,
        Record::CameraRender { .. }
            | Record::Blit { .. }
            | Record::Draws(_)
            | Record::Procedural(_)
    )
}
