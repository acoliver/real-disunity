#[cfg(test)]
mod tests;

use super::{RenderScene, RetainedHost, ViewerError, ViewerOptions, readiness};
use crate::scene_content::validate_scene_content;
use crate::{FrameSettings, InitialContext, SceneContent, SceneStartCamera};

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
            accepted_generation: initial_readiness(scene.as_ref(), &options).accepted,
            queued: std::collections::VecDeque::new(),
            staged_preparations: std::collections::VecDeque::new(),
            changed_inputs: super::render_host::ChangedInputs::default(),
            statistics: None,
            capture_events: std::collections::VecDeque::new(),
            capture_record: None,
            capture_counts: super::capture::CaptureCounts::default(),
            game_facts: super::game_facts::GameFacts::default(),
            remote: None,
            remote_flight: None,
            finished_frames: std::collections::VecDeque::new(),
            remote_failure: None,
            #[cfg(test)]
            preparation_hook: None,
            collect_pending: None,
            submitted_sample: None,
            capture_pool,
            light_diagnostics: super::light_diagnostics::LightDiagnosticsState::default(),
            gpu_timing: super::timing::GpuTimings::new(options.gpu_timing),
            first_drawable_request: None,
            offscreen_offer: super::OffscreenSlot::default(),
            drawable_events: super::render_host::DrawableEvents::default(),
            replacement_events: std::collections::VecDeque::new(),
            published: readiness::Publication::of(&initial_readiness(scene.as_ref(), &options)),
            refused_settings: None,
            refusal_shown: None,
            refusal_applied: 0,
            clipboard: super::clipboard::HostClipboard::default(),
            accessibility: super::accessibility::Accessibility::default(),
            picking: super::picking::Picking::default(),
            work: super::work::WorkServices::default(),
            timers: super::timers::Timers::default(),
            audio: super::AudioService::default(),
            render: initial_render(capture_pool, &options, scene.as_ref()),
            initial_scene: scene.clone(),
            scene,
            preparation_limit: 64,
            live_game_edits: std::sync::Arc::default(),
            initial_content: supplier,
            objects: super::BTreeMap::new(),
            visible: super::BTreeMap::new(),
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
        if let Some(scene) = host.scene.clone() {
            host.derive_maps(&scene);
        }
        host
    }

    pub(super) fn derive_maps(&mut self, scene: &RenderScene) {
        self.visible.clear();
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
        self.picking.initialize(scene.pick_tables(), &self.objects);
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
                let options = self.options.clone();
                self.capture_pool = candidate.capture_pool;
                let render = self.lent();
                render.capture_pool = candidate.capture_pool;
                render
                    .captures
                    .resolve_frame(&options, candidate.capture_pool)?;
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
        self.lent().readiness = initial_readiness(Some(&scene), &candidate.options);
        self.published = readiness::Publication::of(&self.lent().readiness);
        self.options = candidate.options;
        self.lent().capture_pool = candidate.capture_pool;
        self.capture_pool = candidate.capture_pool;
        self.validate_initial_captures()?;
        self.size = context.surface_extent;
        self.input_state.surface_extent = Some(context.surface_extent);
        self.initial_scene = Some(scene.clone());
        self.scene = Some(scene.clone());
        self.derive_maps(&scene);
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

fn initial_render(
    capture_pool: u64,
    options: &ViewerOptions,
    scene: Option<&RenderScene>,
) -> super::RenderHost {
    super::RenderHost::new(
        capture_pool,
        options,
        initial_readiness(scene, options),
        scene.is_some(),
    )
}

pub(super) fn initial_readiness(
    scene: Option<&RenderScene>,
    options: &ViewerOptions,
) -> readiness::Readiness {
    readiness::Readiness {
        queue: std::collections::VecDeque::new(),
        accepted: 0,
        ready: 0,
        published: 0,
        metadata: readiness::SceneReadiness::new(scene, options),
        replacement_events: std::collections::VecDeque::new(),
        overlay: None,
        page_wait: false,
        geometry_wait: false,
        camera: (options.pose, options.camera, options.camera_convention),
        world_view: None,
        shadow_policy: None,
        camera_history: super::camera::CameraHistory::default(),
    }
}
