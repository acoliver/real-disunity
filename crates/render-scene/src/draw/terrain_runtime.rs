use super::{DrawCount, DrawError, GpuTerrain, SceneGpu};
use crate::renderer::ScenePipelines;
use crate::terrain::pages::scene::ScenePages;
use wgpu::BindGroup;
use worldrunner_render_program::error::ProgramError;
use worldrunner_render_program::runtime::PreparedPipeline;
#[cfg(test)]
mod test_hooks;

impl SceneGpu {
    /// The prepared pipeline the terrain draws with in `pipelines`, made the first time a pass
    /// needs it and found in a map afterwards. `None` when the scene has no terrain or its pages
    /// have nothing to draw this frame.
    fn terrain_pipeline(
        &self,
        pipelines: &ScenePipelines,
        page_slot: impl Fn(&ScenePages) -> Option<usize>,
    ) -> Result<Option<std::sync::Arc<PreparedPipeline>>, ProgramError> {
        use crate::terrain::program::Surface;
        let Some(terrain) = &self.terrain else {
            return Ok(None);
        };
        if !self.draws_terrain_in_camera_passes() {
            return Ok(None);
        }
        let slot = match terrain.pages().map(|pages| page_slot(&pages.read())) {
            Some(None) => return Ok(None),
            Some(Some(slot)) => Some(slot),
            None => None,
        };
        let surface = Surface::new(terrain.layered.is_some(), slot.is_some());
        let pages = || terrain_pages(terrain, slot);
        terrain
            .prepared
            .pipeline(&crate::terrain::prepared::Request {
                context: pipelines.terrain_context(),
                authority: &terrain.authority,
                resources: &terrain.resources,
                surface,
                slot: slot.unwrap_or(0),
                pages: &pages,
            })
            .map(Some)
    }

    /// Prepares the terrain's pipeline for a pass drawn with `pipelines` in the frame `frame`,
    /// before the pass opens, where a refusal is still an error rather than a lost draw. The
    /// pipelines are selected for the frame's receiver, convention and winding as the draw
    /// selects them. A pass that was not prepared makes its pipeline when it first draws.
    ///
    /// # Errors
    /// Fails when the runtime refuses the terrain's program, set or pipeline for the context.
    pub(crate) fn prepare_terrain(
        &self,
        pipelines: &ScenePipelines,
        frame: &crate::frame::FrameUniform,
    ) -> Result<(), worldrunner_render_post::FrameError> {
        let selected = self.selected_pipelines(pipelines, frame);
        self.prepare_terrain_selected(&selected)
    }

    pub(super) fn prepare_terrain_selected(
        &self,
        pipelines: &ScenePipelines,
    ) -> Result<(), worldrunner_render_post::FrameError> {
        if self.terrain.is_none() || !self.draws_terrain_in_camera_passes() {
            return Ok(());
        }
        self.terrain_pipeline(pipelines, ScenePages::prepared_slot)
            .map(drop)
            .map_err(
                |error| worldrunner_render_post::FrameError::FeaturePreparation {
                    feature: "terrain",
                    reason: error.to_string(),
                },
            )
    }

    /// Prepares the terrain for a replay of the frame being drawn, as
    /// [`prepare_terrain`](Self::prepare_terrain) does for a frame about to be committed.
    ///
    /// # Errors
    /// As [`prepare_terrain`](Self::prepare_terrain).
    pub(crate) fn prepare_terrain_replay(
        &self,
        pipelines: &ScenePipelines,
    ) -> Result<(), worldrunner_render_post::FrameError> {
        if self.terrain.is_none() {
            return Ok(());
        }
        self.prepare_terrain(pipelines, &self.drawing_uniform())
    }

    /// Records whether a game feature draws the terrain surface. The renderer sets it from its
    /// game inventory whenever it takes the scene's inputs, so every pass of a frame agrees, and
    /// the stock surface's GPU resources follow it.
    ///
    /// # Errors
    /// Returns the error of making the stock surface's resources when the game stops replacing it.
    pub(crate) fn set_terrain_surface_replaced(
        &self,
        device: &wgpu::Device,
        replaced: bool,
    ) -> Result<(), DrawError> {
        self.terrain_surface_replaced.store(replaced);
        self.terrain
            .as_ref()
            .map_or(Ok(()), |terrain| terrain.sync_surface(device, replaced))
    }

    /// Whether the camera passes draw the terrain: the opaque colour pass, the depth prepass,
    /// the metadata prefixes and the capture terms. The shadow casters draw it whatever a game
    /// draws.
    pub(crate) fn draws_terrain_in_camera_passes(&self) -> bool {
        !self.terrain_surface_replaced.load()
    }

    /// The surface source the scene's terrain is drawn with.
    pub(crate) fn terrain_surface(&self) -> Option<crate::terrain::program::Surface> {
        self.terrain.as_ref().map(|terrain| {
            crate::terrain::program::Surface::new(
                terrain.layered.is_some(),
                terrain.pages().is_some(),
            )
        })
    }

    /// Records the terrain through the program runtime: the prepared pipeline and material set
    /// once, the shadow group when there is one, then the geometry. The frame group and the
    /// screen group are the pass's, bound before this.
    ///
    /// The pipeline, the set and the geometry are made the first time a pass needs them and
    /// found in maps afterwards, so a steady-state frame builds nothing. Frames that call
    /// [`prepare_terrain`](Self::prepare_terrain) before they open the pass find them made.
    ///
    /// # Panics
    /// Panics when the runtime refuses the terrain's program, which the program tests rule out
    /// for every context the crate builds.
    pub(crate) fn draw_terrain_runtime<P: worldrunner_render_program::runtime::PassCommands>(
        &self,
        pass: &mut P,
        pipelines: &ScenePipelines,
        shadow: Option<&BindGroup>,
    ) -> (DrawCount, bool) {
        let Some(terrain) = self
            .terrain
            .as_ref()
            .filter(|_| self.draws_terrain_in_camera_passes())
        else {
            return (DrawCount::default(), false);
        };
        let Some(pipeline) = self
            .terrain_pipeline(pipelines, ScenePages::draw_slot)
            .expect("the terrain's program prepares against the layouts of its context")
        else {
            return (DrawCount::default(), false);
        };
        pipeline.bind(pass);
        if let Some(shadow) = shadow {
            pass.set_bind_group(2, shadow, &[]);
        }
        let count = if let Some(streaming) = &terrain.streaming {
            streaming.draw_prepared(pass, &pipeline, terrain, &self.drawing_uniform())
        } else {
            Self::draw_terrain_mesh(pass, &pipeline, terrain)
        };
        #[cfg(test)]
        paths::runtime();
        (count, true)
    }

    /// Records the one mesh of a terrain that is not streamed through a prepared pipeline.
    pub(super) fn draw_terrain_mesh<P: worldrunner_render_program::runtime::PassCommands>(
        pass: &mut P,
        pipeline: &PreparedPipeline,
        terrain: &GpuTerrain,
    ) -> DrawCount {
        let lod = terrain.lod.as_ref().expect("nonstreaming mesh");
        terrain.prepared.draw_mesh(
            pass,
            pipeline,
            &lod.vertices,
            &lod.indices,
            lod.index_count,
            &terrain.instances,
        );
        DrawCount {
            calls: 1,
            instances: 1,
        }
    }
}

/// The page cache and the page table of `slot` that a pages surface's material set reads.
fn terrain_pages(terrain: &GpuTerrain, slot: Option<usize>) -> crate::terrain::prepared::Pages {
    let shared = terrain.pages().expect("a pages surface has pages");
    let pages = shared.read();
    crate::terrain::prepared::Pages {
        texture: pages.cache.texture(),
        view: pages.cache.texture_view(),
        table: wgpu::Buffer::clone(&pages.tables[slot.expect("a pages surface has a slot")]),
    }
}

/// How many times this thread recorded terrain through the program runtime, for tests that prove
/// a draw took it. A terrain that draws nothing counts nowhere.
#[cfg(test)]
pub(crate) mod paths {

    thread_local! {
        static RECORDED: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
    }

    pub(crate) fn recorded() -> u64 {
        RECORDED.get()
    }

    pub(super) fn runtime() {
        RECORDED.set(RECORDED.get() + 1);
    }
}
