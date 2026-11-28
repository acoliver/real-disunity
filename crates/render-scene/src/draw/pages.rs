use super::SceneGpu;
use crate::terrain::pages::scene::{
    ScenePages, TerrainPageSource, TerrainResidencyError, TerrainResidencyRequest,
};
use worldrunner_render_gpu::{
    configuration::{ConfigurationError, DriverAllocationError},
    submission::SubmissionAuthority,
};
use worldrunner_render_post::FrameError;

impl SceneGpu {
    /// The page cache, present only when the camera passes draw the terrain or a game reads its
    /// material. A replaced terrain that no game reads stages no pages.
    pub(super) fn camera_pages(
        &self,
    ) -> Option<&std::cell::RefCell<crate::terrain::pages::scene::ScenePages>> {
        if !self.stages_terrain_pages() {
            return None;
        }
        self.terrain
            .as_ref()
            .and_then(|terrain| terrain.pages.as_ref())
    }

    pub(super) fn install_terrain_page_policy(
        &mut self,
        device: &wgpu::Device,
        authority: &SubmissionAuthority,
        scene: &worldrunner_render_plan::RenderScene,
    ) -> Result<(), super::DrawError> {
        let Some(policy) = scene
            .terrain()
            .and_then(worldrunner_render_plan::SceneTerrain::page_policy)
        else {
            return Ok(());
        };
        self.enable_terrain_pages(
            device,
            authority,
            TerrainPageSource {
                settings: policy.settings(),
                slots: policy.slots(),
                budget: worldrunner_render_gpu::configuration::AllocationBudget(
                    policy.budget_bytes(),
                ),
                sample: Box::new(|_| unreachable!("scene page policy requires layered terrain")),
            },
        )?;
        Ok(())
    }

    pub(crate) fn clear_capture_pages(&self) {
        if let Some(pages) = self
            .terrain
            .as_ref()
            .and_then(|terrain| terrain.pages.as_ref())
        {
            pages.borrow_mut().clear_capture();
        }
    }

    pub(crate) fn prepare_depth_prefix_pages(
        &self,
        device: &wgpu::Device,
        encoder: &mut wgpu::CommandEncoder,
        frame: &crate::frame::FrameUniform,
        viewport: [u32; 2],
    ) -> Result<(), FrameError> {
        if let Some(pages) = self.camera_pages() {
            pages.borrow_mut().prepare_depth_prefix(
                device,
                encoder,
                frame.selection_view_projection(),
                viewport,
            )?;
        }
        Ok(())
    }

    /// Enables layered material pages on this scene's existing terrain geometry.
    /// Sources return linear decoded layers in normalized terrain coordinates.
    pub fn enable_terrain_pages(
        &mut self,
        device: &wgpu::Device,
        authority: &SubmissionAuthority,
        source: TerrainPageSource,
    ) -> Result<(), ConfigurationError<DriverAllocationError>> {
        let terrain = self.terrain.as_mut().ok_or(ConfigurationError::Invalid(
            "material pages require terrain",
        ))?;
        if terrain.pages.is_some() {
            return Err(ConfigurationError::Invalid(
                "material pages already enabled",
            ));
        }
        let mut pages = ScenePages::with_layered(
            device,
            authority,
            source,
            terrain.page_bounds,
            terrain.layered.clone(),
        )?;
        pages.elevation = terrain.page_elevation;
        terrain.pages = Some(std::cell::RefCell::new(pages));
        Ok(())
    }

    /// Exact selected-page readiness for the currently selected scene material generation.
    pub fn terrain_pages_ready(&self) -> bool {
        self.terrain
            .as_ref()
            .and_then(|terrain| terrain.pages.as_ref())
            .is_none_or(|pages| pages.borrow().ready())
    }

    /// Invalidate an edited normalized source footprint before preparing another frame.
    pub fn invalidate_terrain_pages(&self, minimum: [f64; 2], maximum: [f64; 2]) {
        let pages = self
            .terrain
            .as_ref()
            .and_then(|terrain| terrain.pages.as_ref())
            .expect("material pages enabled");
        pages.borrow_mut().invalidate(minimum, maximum);
    }

    /// Declares the exact camera selection and current source generation for capture.
    pub fn terrain_residency_request(
        &self,
        frame: &crate::frame::FrameUniform,
        viewport: [u32; 2],
    ) -> Result<Option<TerrainResidencyRequest>, TerrainResidencyError> {
        self.select_terrain_pages(frame, viewport);
        Ok(self.camera_pages().map(|pages| pages.borrow().request()))
    }

    pub fn terrain_residency_ready(
        &self,
        request: &TerrainResidencyRequest,
    ) -> Result<bool, TerrainResidencyError> {
        self.terrain
            .as_ref()
            .and_then(|terrain| terrain.pages.as_ref())
            .ok_or(TerrainResidencyError::Stale)?
            .borrow()
            .ready_for(request)
    }

    /// Stages terrain material pages for this view and raster extent in the current submission.
    /// A replaced terrain that no game reads stages no pages.
    ///
    /// # Errors
    /// Returns the preparation error if the terrain upload cannot be recorded.
    pub fn prepare_terrain_pages(
        &self,
        device: &wgpu::Device,
        encoder: &mut wgpu::CommandEncoder,
        frame: &crate::frame::FrameUniform,
        viewport: [u32; 2],
    ) -> Result<(), FrameError> {
        if let Some(pages) = self.camera_pages() {
            pages.borrow_mut().prepare(
                device,
                encoder,
                frame.selection_view_projection(),
                viewport,
            )?;
        }
        Ok(())
    }

    pub(crate) fn select_terrain_pages(
        &self,
        frame: &crate::frame::FrameUniform,
        viewport: [u32; 2],
    ) {
        if let Some(pages) = self.camera_pages() {
            let mut pages = pages.borrow_mut();
            pages.select(frame.selection_view_projection(), viewport);
        }
    }

    pub(crate) fn has_terrain_pages(&self) -> bool {
        self.terrain
            .as_ref()
            .is_some_and(|terrain| terrain.pages.is_some())
            && self.stages_terrain_pages()
    }

    pub(crate) fn resident_frame(&self) -> crate::frame::FrameUniform {
        self.frame.get().expect("set a frame before drawing")
    }
}
