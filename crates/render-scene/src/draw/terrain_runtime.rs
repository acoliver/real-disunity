use super::{DrawCount, GpuTerrain, SceneGpu};
use crate::renderer::ScenePipelines;
use crate::terrain::pages::scene::ScenePages;
use wgpu::BindGroup;
use worldrunner_render_program::error::ProgramError;
use worldrunner_render_program::runtime::PreparedPipeline;

impl SceneGpu {
    /// The prepared pipeline the terrain draws with in `pipelines`, made the first time a pass
    /// needs it and found in a map afterwards. `None` when the scene has no terrain or its pages
    /// have nothing to draw this frame.
    fn terrain_pipeline(
        &self,
        pipelines: &ScenePipelines,
        page_slot: impl Fn(&ScenePages) -> Option<usize>,
    ) -> Result<Option<std::rc::Rc<PreparedPipeline>>, ProgramError> {
        use crate::terrain::program::Surface;
        let Some(terrain) = &self.terrain else {
            return Ok(None);
        };
        let slot = match terrain
            .pages
            .as_ref()
            .map(|pages| page_slot(&pages.borrow()))
        {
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
        if self.terrain.is_none() {
            return Ok(());
        }
        self.terrain_pipeline(&selected, ScenePages::prepared_slot)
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

    /// How many prepared pipelines and sets the terrain keeps.
    #[cfg(test)]
    pub(crate) fn kept_terrain(&self) -> (usize, usize) {
        self.terrain
            .as_ref()
            .map_or((0, 0), |terrain| terrain.prepared.kept())
    }

    /// Records whether a game feature draws the terrain surface. The renderer sets it from its
    /// game inventory whenever it takes the scene's inputs, so every pass of a frame agrees.
    pub(crate) fn set_terrain_surface_replaced(&self, replaced: bool) {
        let mut surface = self.terrain_surface.get();
        surface.replaced = replaced;
        self.terrain_surface.set(surface);
    }

    /// Records whether a game feature reads the terrain material, which the renderer sets with
    /// [`Self::set_terrain_surface_replaced`]. A replaced surface that a game reads stages its
    /// material pages for the game; one that no game reads stages none.
    pub(crate) fn set_terrain_material_read(&self, read: bool) {
        let mut surface = self.terrain_surface.get();
        surface.material_read = read;
        self.terrain_surface.set(surface);
    }

    /// Whether the camera passes draw the terrain: the opaque colour pass, the depth prepass,
    /// the metadata prefixes and the capture terms. The shadow casters draw it whatever a game
    /// draws.
    pub(crate) fn draws_terrain_in_camera_passes(&self) -> bool {
        !self.terrain_surface.get().replaced
    }

    /// Whether the frame stages the terrain's material pages: the camera passes draw the
    /// terrain, or a game reads its material.
    pub(crate) fn stages_terrain_pages(&self) -> bool {
        let surface = self.terrain_surface.get();
        !surface.replaced || surface.material_read
    }

    /// The surface source a game shades the terrain with in the frame being prepared, and the
    /// imports of its material set; `None` without terrain, for a paged terrain whose pages the
    /// frame does not stage, and while the root page is not resident, when the stock terrain
    /// skips the surface too. Call it after the frame prepares its pages.
    pub(crate) fn terrain_material_lend(
        &self,
    ) -> Option<(
        crate::terrain::program::Surface,
        Vec<worldrunner_render_program::runtime::Import>,
    )> {
        let terrain = self.terrain.as_ref()?;
        let slot = match &terrain.pages {
            None => None,
            Some(_) if !self.stages_terrain_pages() => return None,
            Some(pages) => Some(pages.borrow().draw_slot()?),
        };
        let surface =
            crate::terrain::program::Surface::new(terrain.layered.is_some(), slot.is_some());
        let pages = slot.map(|slot| terrain_pages(terrain, Some(slot)));
        let imports =
            crate::terrain::prepared::material_imports(surface, &terrain.resources, pages.as_ref());
        Some((surface, imports))
    }

    /// What the stock terrain binds its surface and material from, and the surface source it
    /// draws with.
    pub(crate) fn terrain_resources(
        &self,
    ) -> Option<(
        std::sync::Arc<crate::terrain::prepared::Resources>,
        crate::terrain::program::Surface,
    )> {
        let surface = self.terrain_surface()?;
        self.terrain
            .as_ref()
            .map(|terrain| (terrain.resources.clone(), surface))
    }

    /// The surface source the scene's terrain is drawn with.
    pub(crate) fn terrain_surface(&self) -> Option<crate::terrain::program::Surface> {
        self.terrain.as_ref().map(|terrain| {
            crate::terrain::program::Surface::new(
                terrain.layered.is_some(),
                terrain.pages.is_some(),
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
            pass.set_bind_group(2, shadow);
        }
        let count = if let Some(streaming) = &terrain.streaming {
            streaming.draw_prepared(pass, &pipeline, (terrain, &self.drawing_uniform()))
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
            (&lod.vertices, &lod.indices, lod.index_count),
            &terrain.instances,
        );
        DrawCount {
            calls: 1,
            instances: 1,
        }
    }
}

/// What the game inventory asks of the terrain surface in this generation.
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct TerrainSurfaceUse {
    /// A game feature draws the surface, so the camera passes do not.
    replaced: bool,
    /// A game feature reads the surface's material.
    material_read: bool,
}

/// The page cache and the page table of `slot` that a pages surface's material set reads.
fn terrain_pages(terrain: &GpuTerrain, slot: Option<usize>) -> crate::terrain::prepared::Pages {
    let pages = terrain
        .pages
        .as_ref()
        .expect("a pages surface has pages")
        .borrow();
    crate::terrain::prepared::Pages {
        texture: pages.cache.texture(),
        view: pages.cache.texture_view(),
        table: pages.tables[slot.expect("a pages surface has a slot")].clone(),
    }
}

/// How many times this thread recorded terrain through the program runtime, for tests that prove
/// a draw took it. A terrain that draws nothing counts nowhere.
#[cfg(test)]
pub(crate) mod paths {
    use std::cell::Cell;

    thread_local! {
        static RECORDED: Cell<u64> = const { Cell::new(0) };
    }

    pub(crate) fn recorded() -> u64 {
        RECORDED.get()
    }

    pub(super) fn runtime() {
        RECORDED.set(RECORDED.get() + 1);
    }
}
