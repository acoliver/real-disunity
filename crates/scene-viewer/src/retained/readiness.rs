use super::replacement::Replacement;
use super::{
    BTreeMap, CameraPose, ObjectId, RenderScene, RetainedHost, RetainedUpdate, SceneCamera,
    SceneEffects, SceneObject, ViewerError, ViewerOptions,
};
use std::{
    any::Any,
    collections::VecDeque,
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
        mpsc,
    },
    task::Poll,
};
use worldrunner_render_plan::{PickTables, SceneGeometry, SceneResources};
use worldrunner_render_scene::draw::PreparedScene;

#[derive(Debug)]
pub(crate) enum QueuedUpdate {
    Edit(RetainedUpdate),
    GameOnly,
    ReplaceScene(Replacement),
}

#[derive(Clone, Copy)]
pub(crate) struct SceneReadiness {
    pub pages_enabled: bool,
    pub capture_features: [bool; 6],
    pub capture_ao_format: wgpu::TextureFormat,
}

impl SceneReadiness {
    pub(super) fn new(scene: Option<&RenderScene>, options: &ViewerOptions) -> Self {
        let effects = scene.and_then(RenderScene::effects);
        let replaced = options.game.passes.stock_replacement();
        Self {
            pages_enabled: stock_pages_enabled(scene.and_then(RenderScene::terrain), replaced),
            capture_features: super::capture::features(effects, replaced),
            capture_ao_format: super::capture::ao_format(effects),
        }
    }
}

/// What main knows of the renderer's publication progress, sent with each change.
#[derive(Clone, Copy)]
pub(crate) struct Publication {
    pub generation: u64,
    pub ready: u64,
    pub metadata: SceneReadiness,
    pub page_wait: bool,
    pub geometry_wait: bool,
    /// The published camera, which the view uses when no world frame names one.
    pub camera: (CameraPose, SceneCamera, worldrunner_camera::ViewConvention),
    /// The view of the latest published world frame.
    pub world_view: Option<worldrunner_render_scene::SceneView>,
}

impl Publication {
    pub(crate) fn of(readiness: &Readiness) -> Self {
        Self {
            generation: readiness.published,
            ready: readiness.ready,
            metadata: readiness.metadata,
            page_wait: readiness.page_wait,
            geometry_wait: readiness.geometry_wait,
            camera: readiness.camera,
            world_view: readiness.world_view,
        }
    }

    /// The view drawn at `size`, or none without an extent to draw at.
    pub(crate) fn view(
        &self,
        has_extent: bool,
        size: [u32; 2],
    ) -> Result<Option<worldrunner_render_scene::SceneView>, ViewerError> {
        if !has_extent {
            return Ok(None);
        }
        if let Some(view) = self.world_view {
            return Ok(Some(view));
        }
        let (pose, lens, convention) = self.camera;
        Ok(Some(worldrunner_render_scene::SceneView::with_convention(
            pose,
            lens,
            worldrunner_render_scene::Viewport {
                width: size[0],
                height: size[1],
            },
            convention,
        )?))
    }
}

/// What main knows of one accepted preparation the renderer has not yet published.
#[derive(Clone, Copy)]
#[allow(dead_code)]
pub(crate) struct Queued {
    pub generation: u64,
    pub metadata: SceneReadiness,
    pub replacement: bool,
}

pub(crate) struct GameEdit {
    pub edit: Box<dyn Any + Send>,
    pub credit: Credit,
}

pub(crate) struct Credit(Arc<AtomicUsize>);

impl Drop for Credit {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::AcqRel);
    }
}

pub(crate) struct Preparation {
    pub generation: u64,
    pub game: Option<GameEdit>,
    /// The scene immediately before a settings edit, moved here until it publishes.
    pub(super) before_settings: Option<Box<RenderScene>>,
    pub pick_scene: Option<Arc<RenderScene>>,
    /// What picking reads once this edit publishes, when the edit can change it.
    pub pick_tables: Option<PickTables>,
    pub update: QueuedUpdate,
    pub scene: Option<mpsc::Receiver<Result<PreparedScene, ViewerError>>>,
    pub ids: Vec<ObjectId>,
    pub decal_ids: Vec<u64>,
    pub visibility: BTreeMap<ObjectId, bool>,
    pub metadata: SceneReadiness,
    pub(super) dependencies: Dependencies,
    /// The prepared bytes of an in-place resource edit, until publication uploads them.
    pub edit: Option<super::resource_edits::PreparedEdit>,
}

impl Preparation {
    pub(crate) fn poll_scene(&self) -> Poll<Result<Option<PreparedScene>, ViewerError>> {
        let Some(receive) = &self.scene else {
            return Poll::Ready(Ok(None));
        };
        match receive.try_recv() {
            Ok(result) => Poll::Ready(result.map(Some)),
            Err(mpsc::TryRecvError::Empty) => Poll::Pending,
            Err(mpsc::TryRecvError::Disconnected) => Poll::Ready(Err(ViewerError::Driver(
                "scene preparation worker disconnected".into(),
            ))),
        }
    }
}

#[derive(Clone, Copy, Default)]
pub(super) struct Dependencies {
    pub(super) pages: bool,
    pub(super) geometry: bool,
}

/// What main may know of the renderer's readiness progress.
#[derive(Clone, Copy)]
pub(crate) struct Progress {
    pub accepted: u64,
    pub ready: u64,
    pub published: u64,
    pub page_wait: bool,
    pub geometry_wait: bool,
    pub queued: usize,
}

pub(crate) struct Readiness {
    pub queue: VecDeque<Preparation>,
    pub accepted: u64,
    pub ready: u64,
    pub published: u64,
    pub metadata: SceneReadiness,
    pub(crate) replacement_events: VecDeque<(u64, super::SceneReplacementOutcome)>,
    pub(crate) overlay: Option<Arc<worldrunner_render_scene::simulation::UiOverlay>>,
    pub page_wait: bool,
    pub geometry_wait: bool,
    pub camera: (CameraPose, SceneCamera, worldrunner_camera::ViewConvention),
    /// The view of the latest published world frame, which the host draws in place of `camera`.
    pub world_view: Option<worldrunner_render_scene::SceneView>,
    pub shadow_policy: Option<super::CameraShadowPolicy>,
    pub camera_history: super::camera::CameraHistory,
}

impl Readiness {
    pub(super) fn pending_replacement(&self) -> Option<u64> {
        self.queue.iter().find_map(|front| {
            matches!(front.update, QueuedUpdate::ReplaceScene(_)).then_some(front.generation)
        })
    }

    pub(super) fn rebase_ui(&mut self) {
        for entry in &mut self.queue {
            debug_assert!(matches!(
                entry.update,
                QueuedUpdate::Edit(RetainedUpdate::Ui(_))
            ));
            entry.metadata = self.metadata;
        }
    }

    pub(super) fn publish_front(&mut self) -> Preparation {
        let front = self.queue.pop_front().expect("published front generation");
        assert!(front.generation > self.published);
        self.published = front.generation;
        self.metadata = front.metadata;
        self.page_wait = front.dependencies.pages;
        self.geometry_wait = front.dependencies.geometry;
        if !self.page_wait && !self.geometry_wait {
            self.ready = front.generation;
        }
        if let QueuedUpdate::Edit(update) = &front.update {
            self.publish_edit(update);
        }
        front
    }

    fn publish_edit(&mut self, update: &RetainedUpdate) {
        if let Some(camera) = update.camera_update() {
            self.camera = (camera.pose, camera.lens, camera.convention);
            if camera.shadow_policy.is_some() {
                self.shadow_policy = camera.shadow_policy;
            }
            self.camera_history.publish(camera.continuity);
        }
        match update {
            RetainedUpdate::World(frame) => self.world_view = Some(frame.view),
            RetainedUpdate::Ui(overlay) => self.overlay = Some(Arc::clone(overlay)),
            _ => {}
        }
    }
}

impl RetainedHost {
    fn ensure_editable(&self) -> Result<(), ViewerError> {
        if self.exit {
            return Err(ViewerError::Driver("host is exiting".into()));
        }
        self.require_initial_scene()
    }

    /// Accepts a checked game edit alongside a retained update.
    pub fn apply_with_game<S: worldrunner_render_scene::compositor::GameScene>(
        &mut self,
        update: Option<RetainedUpdate>,
        edit: S::Edit,
    ) -> Result<u64, ViewerError> {
        self.ensure_editable()?;
        if !self.options.game.passes.registers_scene::<S>() {
            return Err(ViewerError::Driver(format!(
                "no game scene receiver registered for {}",
                std::any::type_name::<S>()
            )));
        }
        if let Some(generation) = self.pending_replacement() {
            return Err(ViewerError::PendingScene { generation });
        }
        if self.preparations_in_flight() == self.preparation_limit {
            return Err(ViewerError::BackPressure {
                limit: self.preparation_limit,
            });
        }
        match update.as_ref() {
            None => {}
            Some(RetainedUpdate::Objects(objects)) if !objects.is_empty() => {}
            _ => {
                return Err(ViewerError::Driver(
                    "game edits require no update or a non-empty object update".into(),
                ));
            }
        }
        let Some(credit) = self.acquire_game_edit_credit() else {
            return Err(ViewerError::BackPressure {
                limit: self.preparation_limit,
            });
        };
        if let Some(update) = update {
            self.apply(update)?;
        } else {
            let metadata = SceneReadiness::new(self.scene.as_ref(), &self.options);
            self.enqueue_preparation(
                QueuedUpdate::GameOnly,
                None,
                metadata,
                Dependencies::default(),
                Vec::new(),
                Vec::new(),
            );
        }
        self.staged_preparations
            .back_mut()
            .expect("accepted game edit preparation")
            .game = Some(GameEdit {
            edit: Box::new(edit),
            credit,
        });
        Ok(self.accepted_generation())
    }

    fn acquire_game_edit_credit(&self) -> Option<Credit> {
        let count = &self.live_game_edits;
        let mut current = count.load(Ordering::Acquire);
        loop {
            if current >= self.preparation_limit {
                return None;
            }
            match count.compare_exchange_weak(
                current,
                current + 1,
                Ordering::AcqRel,
                Ordering::Acquire,
            ) {
                Ok(_) => return Some(Credit(Arc::clone(count))),
                Err(actual) => current = actual,
            }
        }
    }

    /// Bounds accepted updates, including completed preparations awaiting publication.
    /// A full queue returns `ViewerError::BackPressure` without changing scene state.
    /// CPU texture, geometry and terrain preparation run off-thread. GPU allocation and upload still
    /// run on the event thread at an admitted frame boundary. They wait for the GPU only when a
    /// resource edit exceeds the presentation budget while replaced storage is still in use.
    pub fn with_preparation_limit(
        scene: RenderScene,
        options: ViewerOptions,
        limit: usize,
    ) -> Result<Self, ViewerError> {
        if limit == 0 {
            return Err(ViewerError::InvalidOptions(
                "preparation limit must be positive",
            ));
        }
        let mut host = Self::new(scene, options)?;
        host.preparation_limit = limit;
        Ok(host)
    }

    /// What main may know of the renderer's readiness progress.
    pub(crate) fn progress(&self) -> Progress {
        let published = &self.published;
        Progress {
            accepted: self.accepted_generation,
            ready: published.ready,
            published: published.generation,
            page_wait: published.page_wait,
            geometry_wait: published.geometry_wait,
            queued: self.queued.len(),
        }
    }

    pub(crate) fn ready_generation(&self) -> u64 {
        self.progress().ready
    }

    /// The generation of the latest frame main published, which a frame drawn
    /// before an accepted update still shows. A step may reply only once a
    /// presentation reports a generation at least as new as the one its
    /// update accepted.
    pub fn published_generation(&self) -> u64 {
        self.progress().published
    }

    pub fn accepted_generation(&self) -> u64 {
        self.progress().accepted
    }

    /// The generation of the queued whole-scene replacement, from main's own mirror.
    pub(crate) fn pending_replacement(&self) -> Option<u64> {
        self.queued
            .iter()
            .find(|queued| queued.replacement)
            .map(|queued| queued.generation)
    }

    /// Counts accepted updates still awaiting preparation or resource readiness.
    pub fn preparations_in_flight(&self) -> usize {
        let progress = self.progress();
        progress.queued + usize::from(progress.page_wait || progress.geometry_wait)
    }

    /// Accepts an edit whose generation becomes ready only when the current view's
    /// selected terrain material pages are resident. Stock material paging must be enabled.
    pub fn apply_with_pages(&mut self, update: RetainedUpdate) -> Result<(), ViewerError> {
        self.apply_with_dependencies(
            update,
            Dependencies {
                pages: true,
                geometry: false,
            },
        )
    }

    /// Accepts an edit whose generation waits for current-view geometry residency.
    pub fn apply_with_geometry(&mut self, update: RetainedUpdate) -> Result<(), ViewerError> {
        self.apply_with_dependencies(
            update,
            Dependencies {
                pages: false,
                geometry: true,
            },
        )
    }

    /// Requires both geometry and material pages before publishing readiness.
    pub fn apply_with_geometry_and_pages(
        &mut self,
        update: RetainedUpdate,
    ) -> Result<(), ViewerError> {
        self.apply_with_dependencies(
            update,
            Dependencies {
                pages: true,
                geometry: true,
            },
        )
    }

    pub(super) fn apply_with_dependencies(
        &mut self,
        update: RetainedUpdate,
        dependencies: Dependencies,
    ) -> Result<(), ViewerError> {
        self.ensure_editable()?;
        let waits = dependencies.pages || dependencies.geometry;
        if let Some(generation) = self.pending_replacement()
            && (waits || !matches!(update, RetainedUpdate::Ui(_)))
        {
            return Err(ViewerError::PendingScene { generation });
        }
        if self.preparations_in_flight() == self.preparation_limit {
            return Err(ViewerError::BackPressure {
                limit: self.preparation_limit,
            });
        }
        if let RetainedUpdate::ReplaceScene(content) = update {
            return self.enqueue_replacement(*content, dependencies);
        }
        let terrain = match &update {
            RetainedUpdate::Terrain(terrain) => terrain.as_deref(),
            _ => self.scene().terrain(),
        };
        dependencies.validate_pages(terrain, &self.options)?;
        let accepted = self.accepted_generation();
        self.apply_edit(update)?;
        if self.accepted_generation() != accepted {
            let back = self
                .staged_preparations
                .back_mut()
                .expect("accepted update");
            back.dependencies = dependencies;
        }
        Ok(())
    }

    pub(crate) fn validate_streamed_effects(effects: &SceneEffects) -> Result<(), ViewerError> {
        worldrunner_render_scene::post_settings(effects)?;
        if let Some(water) = effects.water() {
            worldrunner_render_scene::water::validate_settings(water)?;
        }
        Ok(())
    }

    pub(super) fn snapshot(
        &self,
        resources: SceneResources,
        meshes: Vec<worldrunner_render_plan::SceneMesh>,
        objects: &BTreeMap<ObjectId, SceneObject>,
        effects: Option<SceneEffects>,
    ) -> Result<RenderScene, ViewerError> {
        // A resource replacement keeps the scene's skeletons and poses, which objects still name.
        let current = self.scene().geometry();
        let geometry = SceneGeometry::new_with_skinning_resources(
            meshes,
            objects.values().copied().collect(),
            current.skeletons().to_vec(),
            current.skin_poses().to_vec(),
        )
        .map_err(|error| ViewerError::Driver(error.to_string()))?;
        self.scene()
            .with_resources(resources, geometry, effects)
            .map_err(|error| ViewerError::Driver(error.to_string()))
    }

    pub(super) fn enqueue(&mut self, update: RetainedUpdate, rebuild: bool) {
        debug_assert!(
            !rebuild || !self.objects_stale,
            "a rebuild prepares the materialized scene, so its objects must be current"
        );
        let pick_scene = rebuild.then(|| Arc::new(self.scene().clone()));
        // Only for edits that can change the tables: UI edits queued behind a scene replacement
        // are accepted against the tables it replaces.
        let pick_tables = (rebuild || super::resource_edits::is_resource_edit(&update))
            .then(|| self.scene().pick_tables());
        let metadata = SceneReadiness::new(self.scene.as_ref(), &self.options);
        let ids = if rebuild {
            self.objects.keys().copied().collect()
        } else {
            Vec::new()
        };
        let decal_ids = if rebuild
            || matches!(
                &update,
                RetainedUpdate::Decal(_) | RetainedUpdate::Settings(_)
            ) {
            self.decals.keys().copied().collect()
        } else {
            Vec::new()
        };
        self.enqueue_preparation(
            QueuedUpdate::Edit(update),
            pick_scene,
            metadata,
            Dependencies::default(),
            ids,
            decal_ids,
        );
        self.staged_preparations
            .back_mut()
            .expect("queued edit")
            .pick_tables = pick_tables;
    }

    pub(super) fn enqueue_preparation(
        &mut self,
        update: QueuedUpdate,
        pick_scene: Option<Arc<RenderScene>>,
        metadata: SceneReadiness,
        dependencies: Dependencies,
        ids: Vec<ObjectId>,
        decal_ids: Vec<u64>,
    ) {
        let generation = self
            .accepted_generation
            .checked_add(1)
            .expect("retained generation overflow");
        let scene = pick_scene.clone().map(|scene| {
            let (send, receive) = mpsc::sync_channel(1);
            // GPU objects remain on the event thread. CPU content preparation
            // runs here; publication never joins or waits for this worker.
            #[cfg(test)]
            let hook = self.preparation_hook.take();
            std::thread::spawn(move || {
                #[cfg(test)]
                if let Some(hook) = hook {
                    hook();
                }
                let result = prepare(&scene);
                // A closed receiver means the host exited and cancelled this update.
                let _ = send.send(result);
            });
            receive
        });
        let replacement = matches!(update, QueuedUpdate::ReplaceScene(_));
        let object_edit = matches!(&update, QueuedUpdate::Edit(RetainedUpdate::Objects(_)));
        let visibility = if !replacement && (pick_scene.is_some() || object_edit) {
            self.visible.clone()
        } else {
            BTreeMap::new()
        };
        self.staged_preparations.push_back(Preparation {
            before_settings: None,
            generation,
            game: None,
            pick_scene,
            pick_tables: None,
            metadata,
            dependencies,
            update,
            scene,
            ids,
            decal_ids,
            visibility,
            edit: None,
        });
        self.queued.push_back(Queued {
            generation,
            metadata,
            replacement,
        });
        self.accepted_generation = generation;
    }
}

impl Dependencies {
    pub(super) fn validate_pages(
        self,
        terrain: Option<&worldrunner_render_plan::SceneTerrain>,
        options: &ViewerOptions,
    ) -> Result<(), ViewerError> {
        if self.pages && !stock_pages_enabled(terrain, options.game.passes.stock_replacement()) {
            return Err(ViewerError::InvalidOptions(
                "page dependency requires paging",
            ));
        }
        Ok(())
    }
}

fn prepare(scene: &RenderScene) -> Result<PreparedScene, ViewerError> {
    Ok(PreparedScene::new(scene)?)
}

/// Whether stock material paging applies to this terrain: the renderer draws the stock terrain
/// itself only when no game pass replaces it, and the terrain declares a page policy.
fn stock_pages_enabled(
    terrain: Option<&worldrunner_render_plan::SceneTerrain>,
    replaced: worldrunner_render_scene::compositor::StockReplacement,
) -> bool {
    !replaced.terrain_surface
        && terrain
            .and_then(worldrunner_render_plan::SceneTerrain::page_policy)
            .is_some()
}

/// Whether moving from effects `a` to `b` needs the resident scene rebuilt. SSR parameters
/// apply in place; only turning reflections on or off changes the resident pipelines.
pub(super) fn resource_settings_changed(a: Option<&SceneEffects>, b: &SceneEffects) -> bool {
    use worldrunner_render_scene::draw::reflections_enabled;
    a.is_none_or(|a| {
        a.mesh_alpha() != b.mesh_alpha()
            || a.ssao() != b.ssao()
            || reflections_enabled(a.ssr()) != reflections_enabled(b.ssr())
            || a.water_bodies() != b.water_bodies()
            || a.atmosphere() != b.atmosphere()
            || a.sky() != b.sky()
    })
}

#[cfg(test)]
mod tests;

#[cfg(feature = "test-support")]
impl RetainedHost {
    /// Publish one generation while leaving later settings queued for a possible refusal.
    pub fn publish_next_edit_for_test(&mut self) {
        self.publish_front();
    }

    /// Publish accepted edits through the normal CPU object and overlay tables without a renderer.
    pub fn publish_edits_for_test(&mut self) {
        while !self.queued.is_empty() {
            self.publish_next_edit_for_test();
        }
    }

    /// Refuse a queued settings head at the allocation boundary and deliver the driver's event.
    pub fn refuse_settings_for_test(&mut self, driver: &mut dyn super::RetainedDriver) {
        use worldrunner_render_gpu::census::{MemoryCensus, ResourceClass};
        use worldrunner_render_gpu::configuration::ConfigurationError;
        let census = MemoryCensus::new();
        census.set_capacity(9);
        let refusal = census
            .admits(ResourceClass::Mesh, "settings test", 10)
            .unwrap_err();
        let error = ViewerError::Configuration(ConfigurationError::Memory(refusal));
        assert!(self.reject_settings(&error));
        let ViewerError::Configuration(ConfigurationError::Memory(refusal)) = error else {
            unreachable!();
        };
        let required = refusal.bytes;
        let available = refusal.free;
        let refused = self.refused_settings.take().unwrap();
        let generation = refused.generation;
        self.refusal_shown = Some(refused);
        driver
            .event(
                &mut super::RetainedEventHost { host: self },
                &super::RetainedEvent::SettingsRefused {
                    generation,
                    required,
                    available,
                },
            )
            .unwrap();
        self.refusal_shown = None;
    }

    /// Snapshot the accepted edits, including object changes still awaiting publication.
    pub fn accepted_scene_for_test(&self) -> RenderScene {
        self.scene_with_objects_for_test(&self.objects)
    }

    /// The visible CPU scene after publication or rollback, including incremental object edits.
    pub fn published_scene_for_test(&self) -> RenderScene {
        assert!(self.queued.is_empty());
        self.scene_with_objects_for_test(self.picking.published_objects())
    }

    fn scene_with_objects_for_test(
        &self,
        objects: &BTreeMap<ObjectId, SceneObject>,
    ) -> RenderScene {
        self.scene()
            .with_objects_and_effects(
                objects.values().copied().collect(),
                self.scene().effects().cloned(),
            )
            .unwrap()
    }

    /// Retain the published HUD across a refusal, even when the new HUD has as many quads.
    pub fn published_overlay_for_test(
        &self,
    ) -> Option<&Arc<worldrunner_render_scene::simulation::UiOverlay>> {
        self.render.readiness.overlay.as_ref()
    }

    pub fn published_ui_quads_for_test(&self) -> usize {
        self.published_overlay_for_test()
            .map_or(0, |overlay| overlay.quad_count())
    }
}
