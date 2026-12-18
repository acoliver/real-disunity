//! The parts of one scene frame, each timed as its own scene-phase CPU span: the presentation
//! export, the scene fetch from the host, the UI preparation, the screen offer, the scene
//! tables, the UI update and the lights and camera. `show_frame` keeps their order, so the
//! update's report can say where a scene update's time goes.
use super::{Content, CpuProfile, PlayError, PlayerRetainedDriver, RetainedHost, scene_error};
use crate::player_ui::graphic_textures;
use crate::scene_tables::{Changes, FrameUpdate};
use crate::window_script::CaptureCheck;
use std::collections::BTreeSet;
use std::sync::Arc;
use worldrunner_disunity_runtime::{
    HostError, MeshObjectView, PresentationBase, PresentationExport,
};
use worldrunner_scene_viewer::{RetainedUpdate, SceneObjectEdit};
use worldrunner_world_simulation::presentation::extraction::WorldRenderPlan;
use worldrunner_world_simulation::ui::presentation::UiPresentation;

#[cfg(test)]
#[path = "scene_base_tests.rs"]
mod tests;

/// A candidate carries its own rows until the viewer accepts the whole frame in `step`.
pub(super) struct SceneBase {
    pub(super) base: PresentationBase,
    objects: Arc<Vec<MeshObjectView>>,
}

impl SceneBase {
    pub(super) fn plan(&self) -> &Arc<WorldRenderPlan> {
        self.base.plan()
    }

    #[cfg(test)]
    pub(super) fn objects_for_test(&self) -> &Arc<Vec<MeshObjectView>> {
        &self.objects
    }

    fn from_export(
        export: PresentationExport,
        accepted: Option<&Self>,
        read: impl FnOnce() -> Result<Vec<MeshObjectView>, HostError>,
    ) -> Result<(Self, &'static str), PlayError> {
        let (base, objects, disposition) = match export {
            PresentationExport::Same(base) => {
                let prior = accepted.ok_or_else(|| {
                    PlayError::Invalid("Same presentation without an accepted scene".into())
                })?;
                (base, Arc::clone(&prior.objects), "same")
            }
            PresentationExport::Changed(base) => {
                let objects = match accepted {
                    Some(prior) if base.shares_mesh_views_with(&prior.base) => {
                        Arc::clone(&prior.objects)
                    }
                    _ => Arc::new(read()?),
                };
                (base, objects, "changed")
            }
            PresentationExport::Full(base) => (base, Arc::new(read()?), "full"),
        };
        Ok((Self { base, objects }, disposition))
    }
}

impl PlayerRetainedDriver {
    /// Sends the viewer the scene, UI, lights and camera of the frame the game is at. Each part
    /// opens its own span, so the update's report splits the scene phase by part.
    pub(super) fn show_frame(
        &mut self,
        viewer: &mut RetainedHost,
        frame: u64,
    ) -> Result<(Option<CaptureCheck>, SceneBase), PlayError> {
        let (export, native) = self.export_candidate()?;
        let (candidate, mut ui, disposition) = self.fetch_scene(export)?;
        self.prepare_ui(frame, &mut ui)?;
        let check = self.show_screen(viewer, frame)?;
        self.refresh_stock_scene(&candidate.objects)?;
        let reused = self
            .accepted_base
            .as_ref()
            .is_some_and(|prior| Arc::ptr_eq(&prior.objects, &candidate.objects));
        let counters = self.scene_tables(viewer, &candidate.objects, reused, &ui)?;
        self.update_ui(viewer, &mut ui)?;
        self.lights_camera(viewer, &candidate)?;
        CpuProfile::detail("work_counters", || {
            let native = native
                .map(|profile| format!(" {profile}"))
                .unwrap_or_default();
            format!(
                "scene_objects_prepared={} scene_object_edits={} presentation={disposition} mesh_rows_reused={reused}{native}",
                counters.prepared, counters.edits
            )
        });
        Ok((check, candidate))
    }

    /// Asset generations can advance even when the renderer rows are unchanged.
    fn fetch_scene(
        &mut self,
        export: PresentationExport,
    ) -> Result<(SceneBase, UiPresentation, &'static str), PlayError> {
        let _span = CpuProfile::span("scene_fetch");
        let (candidate, disposition) =
            SceneBase::from_export(export, self.accepted_base.as_ref(), || {
                self.host.mesh_objects()
            })?;
        let ui = self.host.ui_presentation()?;
        self.player_textures
            .refresh(&self.host, graphic_textures(&ui), &mut self.sprites)?;
        Ok((candidate, ui, disposition))
    }

    /// Converts the meshes and mesh textures the stock scene draws. While the viewer shows the
    /// game's screen it draws none of them, so nothing is converted, and a copy that is held is
    /// released by `scene_tables`.
    fn refresh_stock_scene(&mut self, objects: &[MeshObjectView]) -> Result<(), PlayError> {
        if self.screen_offered {
            return Ok(());
        }
        let shown = objects
            .iter()
            .filter_map(|object| object.slots.first())
            .map(|slot| slot.texture)
            .filter(|texture| *texture != 0);
        self.player_textures
            .refresh(&self.host, shown, &mut self.sprites)?;
        self.meshes.refresh(&self.host, objects)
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
        reused: bool,
        ui: &UiPresentation,
    ) -> Result<WorkCounters, PlayError> {
        let _span = CpuProfile::span("scene_tables");
        if self.screen_offered {
            self.release_stock_scene(viewer, ui)?;
            return Ok(WorkCounters {
                prepared: 0,
                edits: 0,
            });
        }
        let changes = Changes {
            meshes: self.meshes.take_changed(),
            textures: self.player_textures.take_changed(),
        };
        // Consume changes only after the screen offer succeeds. A discarded base
        // cannot skip reconciliation, even if all generations stayed the same.
        if can_skip_tables(reused, &changes, self.tables.census().drawn, objects.len()) {
            return Ok(WorkCounters {
                prepared: 0,
                edits: 0,
            });
        }
        let mut removals = self.rebase_tables(viewer)?;
        let content = Content {
            meshes: &self.meshes,
            textures: &self.sprites,
            player_textures: &self.player_textures,
        };
        let mut update = self.tables.update(objects, &content, &changes);
        if !removals.is_empty() {
            removals.append(&mut update.edits);
            update.edits = removals;
        }
        let counters = WorkCounters {
            prepared: update.prepared_objects,
            edits: update.edits.len(),
        };
        self.report(&update.skipped);
        apply(viewer, update)?;
        Ok(counters)
    }

    /// Without an accepted base the viewer holds either the empty opening scene or the prefix
    /// restored after settings refusal. Its handles precede our next append. Returns the removals
    /// of the objects the viewer holds that the tables lost.
    fn rebase_tables(&mut self, viewer: &RetainedHost) -> Result<Vec<SceneObjectEdit>, PlayError> {
        if self.accepted_base.is_some() {
            return Ok(Vec::new());
        }
        let (resources, meshes) = viewer
            .resource_tables()
            .ok_or_else(|| PlayError::Invalid("the viewer has no scene resource tables".into()))?;
        let content = Content {
            meshes: &self.meshes,
            textures: &self.sprites,
            player_textures: &self.player_textures,
        };
        Ok(self
            .tables
            .rebase(resources, meshes, viewer.objects(), &content))
    }

    /// Takes the stock scene out of the viewer, which draws the game's screen in place of it: its
    /// objects, meshes and textures leave the viewer, so it frees them, and Play drops the
    /// converted copies of the meshes and of the textures the UI does not draw. What the scene
    /// holds that the screen's frame reads stays: its lights, effects and camera.
    fn release_stock_scene(
        &mut self,
        viewer: &mut RetainedHost,
        ui: &UiPresentation,
    ) -> Result<(), PlayError> {
        let removals = self.rebase_tables(viewer)?;
        let updates = self
            .tables
            .release(removals)
            .map_err(|error| scene_error("the tables", &error))?;
        apply_updates(viewer, updates)?;
        self.meshes.release();
        let drawn: BTreeSet<u64> = graphic_textures(ui).collect();
        self.player_textures
            .release_unless_drawn(&drawn, &mut self.sprites);
        Ok(())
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
        candidate: &SceneBase,
    ) -> Result<(), PlayError> {
        let _span = CpuProfile::span("lights_camera");
        // The screen's frame draws no objects, so the frame's own list says whether it has any.
        let shown = if self.screen_offered {
            candidate.objects.len()
        } else {
            self.tables.census().drawn
        };
        self.light_and_camera(viewer, candidate.plan().camera_state, shown)
    }
}

// Missing meshes can arrive independently of a change to the presentation.
fn can_skip_tables(reused: bool, changes: &Changes, drawn: usize, listed: usize) -> bool {
    reused && drawn == listed && changes.meshes.is_empty() && changes.textures.is_empty()
}

/// The scene counts the update's work counters report.
pub(super) struct WorkCounters {
    prepared: usize,
    edits: usize,
}

/// Sends the frame's new and changed resources, and then its object edits.
fn apply(viewer: &mut RetainedHost, update: FrameUpdate) -> Result<(), PlayError> {
    apply_updates(viewer, update.into_updates())
}

fn apply_updates(viewer: &mut RetainedHost, updates: Vec<RetainedUpdate>) -> Result<(), PlayError> {
    for update in updates {
        viewer.apply(update).map_err(|error| {
            PlayError::Invalid(format!("the viewer rejects the frame: {error}"))
        })?;
    }
    Ok(())
}
