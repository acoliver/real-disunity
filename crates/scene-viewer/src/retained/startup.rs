#[cfg(test)]
mod tests;

use super::{RenderScene, RetainedHost, ViewerError, ViewerOptions, capture, readiness};
use crate::scene_content::validate_scene_content;
use crate::{FrameSettings, InitialContext, SceneContent, SceneStartCamera};
use std::sync::Arc;

pub(super) type Supplier =
    Box<dyn FnOnce(InitialContext<'_>) -> Result<SceneContent, String> + Send>;

impl RetainedHost {
    pub fn new(scene: RenderScene, options: ViewerOptions) -> Result<Self, ViewerError> {
        let content = concrete_content(scene, &options, None);
        let candidate = validate_scene_content(options, &content)?;
        Ok(Self::build(
            Some(candidate.scene_override.unwrap_or(content.scene)),
            candidate.options,
            candidate.capture_pool,
            None,
        ))
    }

    /// Defers content creation until the rendering adapter and physical surface
    /// extent are known. The supplier runs once if startup reaches content
    /// resolution, after desktop surface compatibility and backend census checks.
    /// Owned paths create a device afterward; shared paths use an existing device.
    /// It cannot be combined with an adapter callback.
    /// Until then edits fail with `InitialSceneUnavailable`, `view` returns `Ok(None)`,
    /// object queries are empty, and generation-zero captures queue for validation.
    pub fn with_initial_content(
        options: ViewerOptions,
        supplier: impl FnOnce(InitialContext<'_>) -> Result<SceneContent, String> + Send + 'static,
    ) -> Result<Self, ViewerError> {
        if options.adapter_callback.is_some() {
            return Err(ViewerError::InvalidOptions(
                "initial content supplier replaces adapter callback",
            ));
        }
        Ok(Self::build(None, options, 0, Some(Box::new(supplier))))
    }

    fn build(
        scene: Option<RenderScene>,
        options: ViewerOptions,
        capture_pool: u64,
        supplier: Option<Supplier>,
    ) -> Self {
        let mut host = Self {
            clipboard: super::clipboard::HostClipboard::default(),
            accessibility: super::accessibility::Accessibility::default(),
            picking: super::picking::Picking::default(),
            work: super::work::WorkServices::default(),
            timers: super::timers::Timers::default(),
            audio: super::AudioService::default(),
            statistics: None,
            gpu_timing: super::timing::GpuTimings::new(options.gpu_timing),
            light_diagnostics: super::light_diagnostics::LightDiagnosticsState::default(),
            captures: capture::Captures::default(),
            first_drawable_generation: None,
            first_drawable_events: std::collections::VecDeque::new(),
            capture_pool,
            offscreen: super::offscreen_slot::OffscreenSlot::default(),
            game_screen: None,
            world_procedural: None,
            ui_layers: None,
            ui_targets: Vec::new(),
            readiness: initial_readiness(scene.as_ref(), &options),
            initial_scene: scene.clone(),
            scene,
            initial_content: supplier,
            objects: super::BTreeMap::new(),
            objects_stale: false,
            decals: super::BTreeMap::new(),
            input_state: super::input::InputState::default(),
            size: options.size,
            options,
            exit: false,
            occluded: false,
            keep_drawing_while_occluded: false,
            window_level: winit::window::WindowLevel::Normal,
            #[cfg(test)]
            texture_tier_memory_override: None,
            #[cfg(test)]
            census_capacity_override: None,
        };
        if let Some(scene) = &host.scene {
            host.derive_maps(Arc::new(scene.clone()));
        }
        host
    }

    pub(super) fn derive_maps(&mut self, scene: Arc<RenderScene>) {
        self.objects = scene
            .geometry()
            .objects()
            .iter()
            .copied()
            .enumerate()
            .map(|(index, object)| (super::ObjectId(index as u64), object))
            .collect();
        self.decals = scene
            .decals()
            .iter()
            .copied()
            .enumerate()
            .map(|(index, decal)| (index as u64, decal))
            .collect();
        self.picking.initialize(scene, &self.objects);
    }

    pub(crate) fn resolve_initial_content(
        &mut self,
        context: InitialContext<'_>,
    ) -> Result<(), ViewerError> {
        // Renderer startup needs the generation-zero snapshot, which is distinct from
        // the working scene used to admit edits after startup.
        if self.initial_scene.is_some() {
            if let Some(callback) = &self.options.adapter_callback
                && let Some(settings) = callback.resolve(context.adapter)?
            {
                // Revalidate the stored scene without cloning it or disturbing queued edits.
                let scene = self.initial_scene.take().expect("concrete startup scene");
                let bundle = concrete_content(scene, &self.options, Some(settings));
                let candidate = validate_scene_content(self.options.clone(), &bundle);
                self.initial_scene = Some(bundle.scene);
                let candidate = candidate?;
                self.options = candidate.options;
                self.capture_pool = candidate.capture_pool;
                self.captures
                    .resolve_frame(&self.options, self.capture_pool)?;
            }
            return Ok(());
        }
        let supplier = self
            .initial_content
            .take()
            .ok_or(ViewerError::InitialSceneUnavailable)?;
        let bundle = supplier(context).map_err(ViewerError::InitialContent)?;
        let candidate = validate_scene_content(self.options.clone(), &bundle)?;
        let scene = candidate.scene_override.unwrap_or(bundle.scene);
        self.readiness = initial_readiness(Some(&scene), &candidate.options);
        self.options = candidate.options;
        self.capture_pool = candidate.capture_pool;
        self.validate_initial_captures()?;
        self.size = context.surface_extent;
        self.input_state.surface_extent = Some(context.surface_extent);
        self.initial_scene = Some(scene.clone());
        self.scene = Some(scene.clone());
        self.derive_maps(Arc::new(scene));
        Ok(())
    }

    pub(super) fn require_initial_scene(&self) -> Result<(), ViewerError> {
        self.scene
            .as_ref()
            .map(|_| ())
            .ok_or(ViewerError::InitialSceneUnavailable)
    }

    pub(crate) fn scene(&self) -> &RenderScene {
        self.scene
            .as_ref()
            .expect("scene resolved before internal access")
    }

    pub(crate) fn initial_scene(&self) -> &RenderScene {
        self.initial_scene
            .as_ref()
            .expect("scene resolved before renderer creation")
    }
}

fn concrete_content(
    scene: RenderScene,
    options: &ViewerOptions,
    settings: Option<FrameSettings>,
) -> SceneContent {
    SceneContent {
        scene,
        camera: SceneStartCamera {
            pose: options.pose,
            lens: options.camera,
            convention: options.camera_convention,
        },
        game: options.game.clone(),
        settings,
    }
}

fn initial_readiness(scene: Option<&RenderScene>, options: &ViewerOptions) -> readiness::Readiness {
    readiness::Readiness {
        queue: std::collections::VecDeque::new(),
        limit: 64,
        accepted: 0,
        ready: 0,
        published: 0,
        metadata: readiness::SceneReadiness::new(scene, options),
        refused_settings: None,
        replacement_events: std::collections::VecDeque::new(),
        overlay: None,
        page_wait: false,
        geometry_wait: false,
        camera: (options.pose, options.camera, options.camera_convention),
        world_view: None,
        shadow_policy: None,
        camera_history: super::camera::CameraHistory::default(),
        #[cfg(test)]
        preparation_hook: None,
    }
}
