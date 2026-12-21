use super::{DrawError, GpuTerrain, SceneGpu};
use crate::terrain::pages::scene::{
    PageSetup, ScenePages, TerrainPageSource, TerrainResidencyError, TerrainResidencyRequest,
};
use std::sync::Arc;
use worldrunner_render_gpu::{
    configuration::{ConfigurationError, DriverAllocationError},
    submission::SubmissionAuthority,
};
use worldrunner_render_post::FrameError;

impl GpuTerrain {
    /// The stock page pool, present once it is made and until a game replaces the terrain.
    pub(super) fn pages(&self) -> Option<Arc<parking_lot::RwLock<ScenePages>>> {
        self.pages.read().clone()
    }

    /// Makes the stock surface's GPU resources match whether a game draws the terrain: the page
    /// pool and the layered source's copies exist only while the camera passes draw it, and the
    /// pool is made again from its setup when the game stops replacing the terrain.
    pub(super) fn sync_surface(
        &self,
        device: &wgpu::Device,
        replaced: bool,
    ) -> Result<(), DrawError> {
        if replaced {
            self.release_stock(device);
            return Ok(());
        }
        if let Some(layered) = &self.layered
            && self.resources.layered.read().is_none()
        {
            *self.resources.layered.write() = Some(layered.resident(device, &self.authority)?);
        }
        if let Some(setup) = &self.page_setup
            && self.pages.read().is_none()
        {
            self.install_pages(device, &self.authority, setup)?;
        }
        Ok(())
    }

    /// Drops the stock pool and the layered copies, and the pipelines and sets built on them.
    fn release_stock(&self, device: &wgpu::Device) {
        let held = self.pages.read().is_some() || self.resources.layered.read().is_some();
        if !held {
            return;
        }
        *self.pages.write() = None;
        *self.resources.layered.write() = None;
        if let Some(layered) = &self.layered {
            layered.release_resident(device);
        }
        self.prepared.clear();
    }

    fn install_pages(
        &self,
        device: &wgpu::Device,
        authority: &SubmissionAuthority,
        setup: &PageSetup,
    ) -> Result<(), ConfigurationError<DriverAllocationError>> {
        let mut pages = ScenePages::with_layered(
            device,
            authority,
            setup.source(),
            self.page_bounds,
            self.layered.clone(),
        )?;
        pages.elevation = self.page_elevation;
        *self.pages.write() = Some(Arc::new(parking_lot::RwLock::new(pages)));
        Ok(())
    }
}

impl SceneGpu {
    /// The page cache, present only when the camera passes draw the terrain. A replaced
    /// terrain stages no pages.
    pub(super) fn camera_pages(&self) -> Option<Arc<parking_lot::RwLock<ScenePages>>> {
        if !self.draws_terrain_in_camera_passes() {
            return None;
        }
        self.terrain.as_ref().and_then(GpuTerrain::pages)
    }

    pub(crate) fn clear_capture_pages(&self) {
        if let Some(pages) = self.terrain.as_ref().and_then(GpuTerrain::pages) {
            pages.write().clear_capture();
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
            pages.write().prepare_depth_prefix(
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
        if terrain.pages().is_some() {
            return Err(ConfigurationError::Invalid(
                "material pages already enabled",
            ));
        }
        let setup = PageSetup::new(source);
        terrain.install_pages(device, authority, &setup)?;
        terrain.page_setup = Some(setup);
        Ok(())
    }

    /// Exact selected-page readiness for the currently selected scene material generation.
    pub fn terrain_pages_ready(&self) -> bool {
        self.terrain
            .as_ref()
            .and_then(GpuTerrain::pages)
            .is_none_or(|pages| pages.read().ready())
    }

    /// Invalidate an edited normalized source footprint before preparing another frame.
    pub fn invalidate_terrain_pages(&self, minimum: [f64; 2], maximum: [f64; 2]) {
        let pages = self
            .terrain
            .as_ref()
            .and_then(GpuTerrain::pages)
            .expect("material pages enabled");
        pages.write().invalidate(minimum, maximum);
    }

    /// Declares the exact camera selection and current source generation for capture.
    pub fn terrain_residency_request(
        &self,
        frame: &crate::frame::FrameUniform,
        viewport: [u32; 2],
    ) -> Result<Option<TerrainResidencyRequest>, TerrainResidencyError> {
        self.select_terrain_pages(frame, viewport);
        Ok(self.camera_pages().map(|pages| pages.read().request()))
    }

    pub fn terrain_residency_ready(
        &self,
        request: &TerrainResidencyRequest,
    ) -> Result<bool, TerrainResidencyError> {
        self.terrain
            .as_ref()
            .and_then(GpuTerrain::pages)
            .ok_or(TerrainResidencyError::Stale)?
            .read()
            .ready_for(request)
    }

    /// Stages terrain material pages for this view and raster extent in the current submission.
    /// A replaced terrain stages no pages.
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
            pages
                .write()
                .prepare(device, encoder, frame.selection_view_projection(), viewport)?;
        }
        Ok(())
    }

    pub(crate) fn select_terrain_pages(
        &self,
        frame: &crate::frame::FrameUniform,
        viewport: [u32; 2],
    ) {
        if let Some(pages) = self.camera_pages() {
            let mut pages = pages.write();
            pages.select(frame.selection_view_projection(), viewport);
        }
    }

    pub(crate) fn has_terrain_pages(&self) -> bool {
        self.terrain
            .as_ref()
            .is_some_and(|terrain| terrain.pages().is_some())
            && self.draws_terrain_in_camera_passes()
    }

    pub(crate) fn resident_frame(&self) -> crate::frame::FrameUniform {
        self.frame.load().expect("set a frame before drawing")
    }
}
