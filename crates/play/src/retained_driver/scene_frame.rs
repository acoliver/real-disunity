//! The parts of one scene frame, each timed as its own scene-phase CPU span: the presentation
//! export, the scene fetch from the host, the UI preparation, the screen offer, the scene
//! tables, the UI update and the lights and camera. `show_frame` keeps their order, so the
//! update's report can say where a scene update's time goes.
use super::{Content, CpuProfile, PlayError, PlayerRetainedDriver, RetainedHost};
use crate::scene_tables::{Changes, FrameUpdate};
use crate::window_script::CaptureCheck;
use worldrunner_disunity_runtime::{MeshObjectView, PresentationBase};
use worldrunner_world_simulation::ui::presentation::UiPresentation;

impl PlayerRetainedDriver {
    /// Sends the viewer the scene, UI, lights and camera of the frame the game is at. Each part
    /// opens its own span, so the update's report splits the scene phase by part.
    pub(super) fn show_frame(
        &mut self,
        viewer: &mut RetainedHost,
        frame: u64,
    ) -> Result<(Option<CaptureCheck>, PresentationBase), PlayError> {
        let (candidate, disposition, native) = self.export_candidate()?;
        let (objects, mut ui) = self.fetch_scene()?;
        self.prepare_ui(frame, &mut ui)?;
        let check = self.show_screen(viewer, frame)?;
        let counters = self.scene_tables(viewer, &objects)?;
        self.update_ui(viewer, &mut ui)?;
        self.lights_camera(viewer, &candidate, objects.is_empty())?;
        CpuProfile::detail("work_counters", || {
            let native = native
                .map(|profile| format!(" {profile}"))
                .unwrap_or_default();
            format!(
                "scene_objects_prepared={} scene_object_edits={} presentation={disposition}{native}",
                counters.prepared, counters.edits
            )
        });
        Ok((check, candidate))
    }

    /// Reads the scene's mesh objects and UI presentation from the host and refreshes the
    /// meshes and textures they show.
    fn fetch_scene(&mut self) -> Result<(Vec<MeshObjectView>, UiPresentation), PlayError> {
        let _span = CpuProfile::span("scene_fetch");
        let objects = self.host.mesh_objects()?;
        let ui = self.host.ui_presentation()?;
        self.refresh(&objects, &ui)?;
        Ok((objects, ui))
    }

    /// Leaves out the UI's draws that cannot be drawn now and stages the frame the player
    /// draws, before the player records its frame so the frame can carry the UI frame's work.
    fn prepare_ui(&mut self, frame: u64, ui: &mut UiPresentation) -> Result<(), PlayError> {
        let _span = CpuProfile::span("ui_prepare");
        let screen = self.ui_screen();
        self.ui
            .prepare(
                ui,
                screen,
                &self.sprites,
                &self.player_textures,
                |message| {
                    eprintln!("{message}");
                },
            )
            .map_err(|error| {
                PlayError::Invalid(format!("frame {frame}: frame refused: {error}"))
            })?;
        Ok(())
    }

    /// Builds the frame's changes and content, updates the tables and sends the viewer the
    /// frame's new and changed resources and its object edits. Returns the counts the update's
    /// work counters report.
    fn scene_tables(
        &mut self,
        viewer: &mut RetainedHost,
        objects: &[MeshObjectView],
    ) -> Result<WorkCounters, PlayError> {
        let _span = CpuProfile::span("scene_tables");
        let changes = Changes {
            meshes: self.meshes.take_changed(),
            textures: self.player_textures.take_changed(),
        };
        let content = Content {
            meshes: &self.meshes,
            textures: &self.sprites,
            player_textures: &self.player_textures,
        };
        let update = self.tables.update(objects, &content, &changes);
        let counters = WorkCounters {
            prepared: update.prepared_objects,
            edits: update.edits.len(),
        };
        self.report(&update.skipped);
        apply(viewer, update)?;
        Ok(counters)
    }

    /// Offers the viewer the render textures the UI's draws read and sends the overlay the UI
    /// frame changed into.
    fn update_ui(
        &mut self,
        viewer: &mut RetainedHost,
        ui: &mut UiPresentation,
    ) -> Result<(), PlayError> {
        let _span = CpuProfile::span("ui_update");
        let screen = self.ui_screen();
        self.offer_ui_textures(viewer, ui);
        if let Some(update) = self.ui.update(
            std::mem::take(ui),
            screen,
            &self.sprites,
            &self.player_textures,
            |message| {
                eprintln!("{message}");
            },
        )? {
            viewer
                .apply(update)
                .map_err(|error| PlayError::Invalid(error.to_string()))?;
        }
        Ok(())
    }

    /// Sends the viewer new scene effects when the frame's lighting changed, and points it at
    /// the game's camera when the frame presents one.
    fn lights_camera(
        &mut self,
        viewer: &mut RetainedHost,
        candidate: &PresentationBase,
        shows_objects: bool,
    ) -> Result<(), PlayError> {
        let _span = CpuProfile::span("lights_camera");
        self.light(viewer)?;
        self.camera(viewer, candidate.plan().camera_state, shows_objects)
    }
}

/// The scene counts the update's work counters report.
pub(super) struct WorkCounters {
    prepared: usize,
    edits: usize,
}

/// Sends the frame's new and changed resources, and then its object edits.
fn apply(viewer: &mut RetainedHost, update: FrameUpdate) -> Result<(), PlayError> {
    for update in update.into_updates() {
        viewer.apply(update).map_err(|error| {
            PlayError::Invalid(format!("the viewer rejects the frame: {error}"))
        })?;
    }
    Ok(())
}
