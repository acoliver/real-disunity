//! Shows the game's screen in place of the stock scene in the frames that have contents for it.
//!
//! The retained host offers the screen before each frame. The frame takes the player's offscreen
//! operations as it always does, and when they export the screen, or an earlier submitted frame
//! wrote it, encodes the screen through the compositor instead of the stock scene, in the same
//! encoder and submission. A frame with neither shows the stock scene.
//!
//! Every submission that encodes the scene does this bookkeeping: ordinary frames and each
//! accumulated capture sample. A frame that shows the screen does not encode the stock scene, so
//! it cannot fill the attachments that scene writes, and a capture of those is refused before
//! anything is submitted (`Renderer::reject_stale_attachments`).

use super::Resident;
use crate::game_screen::{GAME_SCREEN, GameScreen, Ledger};
use crate::retained::queued_offscreen::QueuedOffscreen;
use crate::{RenderHost, ViewerError, presentation::Targets};
use std::sync::Arc;
use worldrunner_render_program::offscreen::ExportWriter;
use worldrunner_render_scene::{
    SceneView,
    compositor::{FrameEncoding, GameScreenFrame, GameScreenPass},
    device::GpuContext,
    draw::SceneGpu,
};

/// The offered screen, what has been written to it, and the pass that samples it.
#[derive(Default)]
pub(super) struct Frames {
    ledger: Ledger<wgpu::Texture, ExportWriter>,
    pass: Option<GameScreenPass>,
}

/// Terrain dependencies of a view that are not resident yet. A frame that shows the screen does
/// not encode the stock scene, which is what normally advances them, so the screen frame stages
/// them itself. The value belongs to the one frame whose view was checked and is never stored.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) struct ViewMisses {
    pub(super) pages: bool,
    pub(super) geometry: bool,
}

impl ViewMisses {
    /// Stages the missing terrain uploads for `view` into `encoder` through `scene`.
    fn stage(
        self,
        scene: &mut SceneGpu,
        device: &wgpu::Device,
        encoder: &mut wgpu::CommandEncoder,
        view: &SceneView,
        viewport: [u32; 2],
    ) -> Result<(), ViewerError> {
        if !(self.pages || self.geometry) {
            return Ok(());
        }
        let frame = worldrunner_render_scene::frame::FrameUniform::new(view, None)?;
        if self.geometry {
            scene.prepare_terrain_geometry(device, encoder, &frame, viewport)?;
        }
        if self.pages {
            scene.prepare_terrain_pages(device, encoder, &frame, viewport)?;
        }
        Ok(())
    }
}

#[cfg(all(test, feature = "test-support", target_os = "linux"))]
fn reject_guarded_show(
    retained: bool,
    writes: bool,
    misses: ViewMisses,
) -> Result<(), ViewerError> {
    if !retained || writes || misses.pages || misses.geometry {
        return Err(ViewerError::Driver(
            "paired original retained show has current writers or terrain misses".into(),
        ));
    }
    Ok(())
}

#[cfg(all(test, feature = "test-support", target_os = "linux"))]
#[path = "game_screen_route.rs"]
mod portable_route;

#[cfg(all(test, feature = "test-support", target_os = "linux"))]
pub(crate) use portable_route::ScreenRoute;

#[cfg(all(test, feature = "test-support", target_os = "linux"))]
impl portable_route::ScreenRoute<wgpu::Texture> {
    pub(crate) fn validate_offer(&self, offered: Option<&GameScreen>) -> Result<(), ViewerError> {
        if self.offer_matches(offered.map(|screen| (screen.texture(), screen.submitted()))) {
            Ok(())
        } else {
            Err(ViewerError::Driver(
                "paired GameScreen host offer does not match its independent route".into(),
            ))
        }
    }

    fn validate_plan(
        &self,
        show: Option<&crate::game_screen::Show<'_, wgpu::Texture>>,
        writes: bool,
        misses: ViewMisses,
    ) -> Result<(), ViewerError> {
        if self.plan_matches(
            show.map(|show| (show.screen, show.retained)),
            writes,
            portable_route::Misses {
                pages: misses.pages,
                geometry: misses.geometry,
            },
        ) {
            Ok(())
        } else {
            Err(ViewerError::Driver(
                "paired GameScreen actual plan does not match its independent route".into(),
            ))
        }
    }
}

/// Offscreen work and terrain dependencies for this encoder.
pub(super) struct ScreenWork<'a> {
    pub(super) operations: &'a mut Option<QueuedOffscreen>,
    pub(super) misses: ViewMisses,
}

pub(super) struct ScreenScene<'a> {
    pub(super) context: &'a GpuContext,
    pub(super) view: &'a SceneView,
    pub(super) targets: &'a Targets,
    /// Local-light capture state; measures only frames that encode the stock scene.
    pub(super) light: &'a mut super::light_diagnostics::LightCaptures,
}

#[cfg(all(test, feature = "test-support", target_os = "linux"))]
#[derive(Clone, Copy)]
pub(crate) struct PairedChecks<'a, 'b> {
    pub(crate) admission: Option<&'a super::paired_preparation::OriginalAdmission<'b>>,
    pub(crate) route: Option<&'a ScreenRoute<wgpu::Texture>>,
}

#[cfg(all(test, feature = "test-support", target_os = "linux"))]
impl PairedChecks<'_, '_> {
    fn validate(
        self,
        show: Option<&crate::game_screen::Show<'_, wgpu::Texture>>,
        writes: bool,
        misses: ViewMisses,
    ) -> Result<(), ViewerError> {
        if let Some(route) = self.route {
            route.validate_plan(show, writes, misses)?;
            if self.admission.is_some()
                && let Some(show) = show
            {
                reject_guarded_show(show.retained, writes, misses)?;
            }
        }
        Ok(())
    }
}

impl ScreenScene<'_> {
    fn render_stock(
        self,
        resident: &mut Resident,
        encoder: &mut wgpu::CommandEncoder,
        scheduler: FrameEncoding<'_>,
    ) -> Result<(), ViewerError> {
        let _encode = crate::cpu_profile::CpuProfile::span("viewer_scene_encode");
        let capture = self.light.begin(resident, self.context, encoder);
        let rendered = resident.render(self.context, self.view, self.targets, encoder, scheduler);
        if rendered.is_ok() {
            self.light
                .finish(resident, self.context.device(), encoder, capture);
        } else {
            self.light.cancel(resident, encoder, capture);
        }
        rendered
    }

    fn prepare_screen(
        &mut self,
        pass: &mut Option<GameScreenPass>,
        scheduler: &mut FrameEncoding<'_>,
        resident: &mut Resident,
        encoder: &mut wgpu::CommandEncoder,
        misses: ViewMisses,
    ) -> Result<worldrunner_render_post::AttachmentView, ViewerError> {
        let color = self.targets.scene_attachments()?.0.clone();
        if pass
            .as_ref()
            .is_none_or(|pass| pass.format() != color.format())
        {
            *pass = Some(scheduler.game_screen_pass(self.context.device(), GAME_SCREEN)?);
        }
        misses.stage(
            resident.scene_mut(),
            self.context.device(),
            encoder,
            self.view,
            color.size(),
        )?;
        self.light.skip_game_screen();
        Ok(color)
    }
}

impl ScreenWork<'_> {
    /// Admits pending work once, or retains work that an earlier refused frame admitted, and
    /// offers it to the scene. The caller keeps a share, so a refused frame can put it back.
    /// Admission checks and leases without allocating, so it is never refused for memory.
    fn admit(
        &mut self,
        resident: &mut Resident,
        encoder: &mut wgpu::CommandEncoder,
        screen: Option<&wgpu::Texture>,
        #[cfg(all(test, feature = "test-support", target_os = "linux"))] paired: PairedChecks<
            '_,
            '_,
        >,
    ) -> Result<Option<ExportWriter>, ViewerError> {
        let Some(queued) = self.operations.take() else {
            return Ok(None);
        };
        let admitted = match queued {
            QueuedOffscreen::Pending(packet) => {
                let _admit = crate::cpu_profile::CpuProfile::span("viewer_offscreen_admit");
                let admitted = packet
                    .admit(encoder)
                    .map_err(|error| ViewerError::Offscreen(error.to_string()))?;
                #[cfg(all(test, feature = "test-support", target_os = "linux"))]
                if let Some(admission) = paired.admission {
                    admission.observe(&admitted)?;
                }
                Arc::new(admitted)
            }
            QueuedOffscreen::Admitted(admitted) => {
                admitted
                    .retain(encoder)
                    .map_err(|error| ViewerError::Offscreen(error.to_string()))?;
                admitted
            }
        };
        let writer = screen
            .map(|texture| {
                admitted.export_writer(GAME_SCREEN, texture).ok_or_else(|| {
                    ViewerError::Offscreen("game screen export has no checked writer".into())
                })
            })
            .transpose()?;
        *self.operations = Some(QueuedOffscreen::Admitted(Arc::clone(&admitted)));
        resident.scene_mut().offer_program_entries(admitted);
        Ok(writer)
    }
}

impl Frames {
    /// The screen the host offers for the next frame, or `None` when it offers none.
    pub(super) fn offer(&mut self, screen: Option<&GameScreen>) {
        if self
            .ledger
            .offer(screen.map(|s| (s.texture(), s.submitted())))
        {
            // The prepared pass owns a sampled view even while stock frames are drawn.
            self.pass = None;
        }
        if let Some((serial, writer)) = screen.and_then(GameScreen::flush_writer) {
            self.ledger.host_write(serial, writer);
        }
    }

    /// Whether `operations` write the offered texture itself under [`GAME_SCREEN`]. An export of
    /// another texture under that name is not a write of the offered screen.
    fn writes_offered(&self, operations: Option<&QueuedOffscreen>) -> bool {
        self.ledger
            .offered()
            .zip(operations)
            .is_some_and(|(screen, work)| work.exports_texture(GAME_SCREEN, screen))
    }

    pub(super) fn covers_stock_scene(&self) -> bool {
        self.ledger.has_submitted_screen()
    }

    /// The frame just encoded was submitted, so the write its operations carried happened.
    pub(super) fn submitted(&mut self, serial: u64) {
        self.ledger.submitted(serial);
    }

    /// Encodes the scene of one frame: the game's screen when there is one to show, otherwise the
    /// stock scene. `work` carries the frame's offscreen operations and
    /// which terrain dependencies of its view the screen frame must stage.
    pub(super) fn render(
        &mut self,
        resident: &mut Resident,
        mut scene: ScreenScene<'_>,
        encoder: &mut wgpu::CommandEncoder,
        mut scheduler: FrameEncoding<'_>,
        mut work: ScreenWork<'_>,
        #[cfg(all(test, feature = "test-support", target_os = "linux"))] paired: PairedChecks<
            '_,
            '_,
        >,
    ) -> Result<(), ViewerError> {
        let writes = self.writes_offered(work.operations.as_ref());
        let show = self.ledger.plan(writes);
        #[cfg(all(test, feature = "test-support", target_os = "linux"))]
        paired.validate(show.as_ref(), writes, work.misses)?;
        let color = if show.is_some() {
            Some(scene.prepare_screen(
                &mut self.pass,
                &mut scheduler,
                resident,
                encoder,
                work.misses,
            )?)
        } else {
            None
        };
        let pass = if show.is_some() {
            Some(self.pass.as_mut().ok_or_else(|| {
                ViewerError::Driver("game screen pass missing after preparation".into())
            })?)
        } else {
            None
        };
        let pending_writer = work.admit(
            resident,
            encoder,
            show.as_ref().filter(|_| writes).map(|show| show.screen),
            #[cfg(all(test, feature = "test-support", target_os = "linux"))]
            paired,
        )?;
        let Some(((show, color), pass)) = show.zip(color).zip(pass) else {
            return scene.render_stock(resident, encoder, scheduler);
        };
        let _encode = crate::cpu_profile::CpuProfile::span("viewer_scene_encode");
        scheduler.encode_game_screen(
            scene.context.device(),
            encoder,
            resident.scene_mut(),
            GameScreenFrame {
                pass,
                screen: show.screen,
                retained: show.retained,
                color: &color,
            },
        )?;
        if let Some(writer) = pending_writer {
            self.ledger.admitted(writer);
        }
        Ok(())
    }
}

impl super::Renderer {
    /// Refuses outputs read from frame attachments that only the stock scene writes while the
    /// frame can show the screen in place of that scene. The screen frame does not encode the
    /// stock scene, so those attachments would hold the contents of an earlier frame. This runs
    /// before the frame takes the host's queued operations or any capture request, so a refusal
    /// leaves both with the host.
    pub(super) fn reject_stale_attachments(
        &self,
        host: &RenderHost,
        id: u64,
    ) -> Result<(), ViewerError> {
        let outputs = host
            .captures
            .recipes
            .get(&id)
            .map_or(&[][..], crate::RetainedCaptureRecipe::outputs);
        if super::capture::Products::requires_stock_scene(outputs)
            && self
                .game_screen
                .ledger
                .will_show(self.game_screen.writes_offered(host.offscreen.as_ref()))
        {
            return Err(ViewerError::UnsupportedScene(
                "capture of frame attachments while the game screen replaces the stock scene",
            ));
        }
        Ok(())
    }

    /// A submitted screen replaces all stock scene draws, including a fitted shadow pass.
    pub(super) fn fit_stock_scene(
        &mut self,
        view: &SceneView,
        retained: Option<&mut super::capture::Products>,
    ) -> Result<bool, ViewerError> {
        let submission = if self.game_screen.covers_stock_scene() {
            None
        } else {
            let capturing = retained.is_some();
            if capturing && let Resident::Shadowed(scene) = &mut self.resident {
                scene.request_shadow_capture();
            }
            self.render_depth_fitted(view, capturing, retained.as_deref())?
        };
        let fitted = submission.is_some();
        if let Some(products) = retained {
            products.bind_scene(self.presentation.scheduler.generation(), submission);
        }
        Ok(fitted)
    }
}

#[cfg(all(test, feature = "test-support", target_os = "linux"))]
mod guarded_show_tests {
    use super::{ViewMisses, reject_guarded_show};

    #[test]
    fn guarded_retained_show_accepts_only_retained_writer_free_ready_dispatch() {
        assert!(reject_guarded_show(true, false, ViewMisses::default()).is_ok());
        assert!(reject_guarded_show(false, false, ViewMisses::default()).is_err());
        assert!(reject_guarded_show(true, true, ViewMisses::default()).is_err());
        assert!(
            reject_guarded_show(
                true,
                false,
                ViewMisses {
                    pages: true,
                    geometry: false,
                },
            )
            .is_err()
        );
        assert!(
            reject_guarded_show(
                true,
                false,
                ViewMisses {
                    pages: false,
                    geometry: true,
                },
            )
            .is_err()
        );
    }
}
