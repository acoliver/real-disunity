use crate::component_store::ComponentStore;
use crate::handles::{Arena, next_world};
use crate::journal::Change;
use crate::{
    ComponentDesc, ComponentError, ComponentHandle, ComponentKind, LimitKind, LocalTransform,
    ObjectHandle, WorldError,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct WorldSettings {
    pub max_objects: u32,
    pub max_components: u32,
}

impl Default for WorldSettings {
    fn default() -> Self {
        Self {
            max_objects: 1 << 20,
            max_components: 1 << 22,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct ObjectDesc {
    pub name: String,
    pub tag: String,
    pub layer: u8,
    pub active: bool,
    pub local_transform: LocalTransform,
}

impl Default for ObjectDesc {
    fn default() -> Self {
        Self {
            name: "GameObject".into(),
            tag: "Untagged".into(),
            layer: 0,
            active: true,
            local_transform: LocalTransform::default(),
        }
    }
}

#[derive(Clone)]
pub(crate) struct Object {
    name: String,
    tag: String,
    layer: u8,
    pub(crate) active: bool,
    pub(crate) parent: Option<ObjectHandle>,
    /// Live objects whose `parent` is this object, kept equal to a scan of all objects.
    /// Handle order is slot order within a world, which is the order `children` reports.
    pub(crate) children: std::collections::BTreeSet<ObjectHandle>,
    /// Every stored component owned by this object, including the transform.
    pub(crate) components: Vec<ComponentHandle>,
    pub(crate) transform: ComponentHandle,
    /// The object whose translation changes this object copies. See `World::set_follow_target`.
    pub(crate) follow: Option<ObjectHandle>,
    /// Live objects whose `follow` is this object, kept equal to a scan of all objects.
    pub(crate) followers: std::collections::BTreeSet<ObjectHandle>,
    pub(crate) renderer: Option<ComponentHandle>,
    pub(crate) mesh_instance: Option<ComponentHandle>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct ObjectSnapshot {
    pub handle: ObjectHandle,
    pub name: String,
    pub tag: String,
    pub layer: u8,
    pub active: bool,
    pub transform: ComponentHandle,
    pub local_transform: LocalTransform,
}

#[derive(Clone, Debug, PartialEq)]
pub struct ComponentSnapshot {
    pub handle: ComponentHandle,
    pub object: ObjectHandle,
    pub desc: ComponentDesc,
}

/// Detached read-only observations. Editing these values cannot change a world.
#[derive(Clone, Debug, PartialEq)]
pub struct WorldSnapshot {
    pub objects: Vec<ObjectSnapshot>,
    pub components: Vec<ComponentSnapshot>,
}

/// The sole owner of live object and component state for a simulation session.
#[cfg_attr(test, derive(Clone))]
pub struct World {
    pub(crate) animation: crate::animation::Animation,
    pub(crate) assets: crate::assets::Assets,
    pub(crate) assets_limit: u32,
    pub(crate) clock: crate::Clock,
    pub(crate) input: crate::input::Input,
    pub(crate) coroutines: crate::coroutines::Coroutines,
    pub(crate) scheduler: crate::timeline::Scheduler,
    pub(crate) physics: crate::physics2d::Physics,
    pub(crate) physics_population: crate::physics2d::population::Population,
    pub(crate) identity: u64,
    presentation_versions: [u64; 5],
    pub(crate) presentation_revisions: Option<&'static crate::PresentationRevisions>,
    pub(crate) pending_managed_revisions: Vec<(ObjectHandle, crate::managed_revisions::ReadKind)>,
    pub(crate) pending_presentation_revisions: [bool; 5],
    pub(crate) pending_presentation_events: Vec<(
        crate::ObjectHandle,
        Option<crate::presentation_revisions::PresentationEventKind>,
        bool,
        crate::presentation_revisions::ChangeKind,
    )>,
    pub(crate) presentation_change_log: crate::presentation_revisions::PresentationChangeLog,
    pub(crate) next_presentation_change: u64,
    pub(crate) camera_selection_cache:
        std::cell::RefCell<Option<(crate::FeedCursor, Option<ComponentHandle>)>>,
    /// Set when a mutation can change the cached camera selection while a batch is staged; the
    /// invalidation publishes when the batch commits.
    pub(crate) staged_camera_selection_changed: bool,
    pub(crate) mesh_objects: crate::presentation::mesh_objects::MeshObjectCache,
    pub(crate) sprite_quads: crate::presentation::sprite_quads::SpriteQuadCache,
    pub(crate) objects: Arena<Object>,
    pub(crate) lifetime: crate::lifetime::Lifetime,
    pub(crate) lifecycle: crate::lifecycle::Lifecycle,
    components: ComponentStore,
    pub(crate) journal: crate::journal::Journal,
    pub(crate) spatial: Option<crate::spatial::SpatialIndex>,
    pub(crate) staging: Option<crate::edits::Staging>,
    pub(crate) graphics: crate::graphics::GraphicsState,
    #[cfg(feature = "ui")]
    pub(crate) rect_size_changes: crate::ui::rect_size_changes::RectSizeChanges,
    #[cfg(feature = "ui")]
    pub(crate) ui_canvas_orders: crate::ui::CanvasOrders,
    pub(crate) shadow_roster: crate::shadows::ShadowRoster,
    pub(crate) shadow_mesh_bounds: std::collections::BTreeMap<u64, crate::shadows::LocalBounds>,
}

impl World {
    /// Publishes presentation changes to host-owned revision counters.
    pub fn observe_presentation_revisions(
        &mut self,
        counters: &'static crate::PresentationRevisions,
    ) {
        counters.invalidate_all();
        self.presentation_revisions = Some(counters);
        self.coroutines
            .observe_cancellations(&counters.managed.shared[1]);
    }

    /// Revisions of committed mutations, in the order of `PresentationRevisions::counters`.
    pub fn presentation_revisions(&self) -> [u64; 5] {
        self.presentation_versions
    }

    pub(crate) fn note_presentation_change(&mut self, index: usize) {
        if self.staging.is_some() {
            self.pending_presentation_revisions[index] = true;
        } else {
            self.publish_presentation_change(index);
        }
    }

    pub(crate) fn publish_staged_presentation_changes(&mut self) {
        for (index, pending) in std::mem::take(&mut self.pending_presentation_revisions)
            .into_iter()
            .enumerate()
        {
            if pending {
                self.publish_presentation_change(index);
            }
        }
    }

    fn publish_presentation_change(&mut self, index: usize) {
        self.presentation_versions[index] = self.presentation_versions[index]
            .checked_add(1)
            .expect("presentation revision overflow");
        if let Some(counters) = self.presentation_revisions {
            counters.publish(index);
        }
    }

    pub fn new(settings: WorldSettings) -> Result<Self, WorldError> {
        Ok(Self {
            animation: crate::animation::Animation::default(),
            assets: crate::assets::Assets::default(),
            assets_limit: settings.max_objects,
            clock: crate::Clock::default(),
            input: crate::input::Input::default(),
            coroutines: crate::coroutines::Coroutines::default(),
            scheduler: crate::timeline::Scheduler::default(),
            physics: crate::physics2d::Physics::default(),
            physics_population: crate::physics2d::population::Population::default(),
            identity: next_world()?,
            presentation_versions: [0; 5],
            presentation_revisions: None,
            pending_managed_revisions: Vec::new(),
            pending_presentation_revisions: [false; 5],
            pending_presentation_events: Vec::new(),
            presentation_change_log: std::collections::VecDeque::new(),
            next_presentation_change: 0,
            camera_selection_cache: std::cell::RefCell::new(None),
            staged_camera_selection_changed: false,
            mesh_objects: crate::presentation::mesh_objects::MeshObjectCache::default(),
            sprite_quads: crate::presentation::sprite_quads::SpriteQuadCache::default(),
            lifetime: crate::lifetime::Lifetime::default(),
            shadow_roster: crate::shadows::ShadowRoster::default(),
            shadow_mesh_bounds: std::collections::BTreeMap::new(),
            lifecycle: crate::lifecycle::Lifecycle::default(),
            objects: Arena::new(settings.max_objects, LimitKind::Objects),
            components: ComponentStore::new(settings.max_components),
            journal: crate::journal::Journal::default(),
            spatial: None,
            staging: None,
            graphics: crate::graphics::GraphicsState::new(),
            #[cfg(feature = "ui")]
            rect_size_changes: crate::ui::rect_size_changes::RectSizeChanges::default(),
            #[cfg(feature = "ui")]
            ui_canvas_orders: crate::ui::CanvasOrders::default(),
        })
    }

    pub fn create_object(&mut self, desc: ObjectDesc) -> Result<ObjectHandle, WorldError> {
        self.ensure_allocation_allowed()?;
        if desc.name.len() > 1024 || desc.tag.len() > 1024 || desc.layer > 31 {
            return Err(WorldError::InvalidObject);
        }
        desc.local_transform.validate()?;
        let object = ObjectHandle(self.objects.vacancy(self.identity)?);
        let transform = ComponentHandle(self.components.vacancy(self.identity)?);
        self.components.insert(
            transform.0,
            ComponentSnapshot {
                handle: transform,
                object,
                desc: ComponentDesc::Transform(desc.local_transform),
            },
        );
        self.objects.insert(
            object.0,
            Object {
                name: desc.name,
                tag: desc.tag,
                layer: desc.layer,
                active: desc.active,
                parent: None,
                children: std::collections::BTreeSet::new(),
                components: vec![transform],
                transform,
                follow: None,
                followers: std::collections::BTreeSet::new(),
                renderer: None,
                mesh_instance: None,
            },
        );
        self.record_change(Change::Created(object));
        self.note_presentation_change(crate::presentation_revisions::HIERARCHY);
        self.note_presentation_event(
            object,
            crate::presentation_revisions::PresentationKind::Hierarchy,
            false,
        );
        self.note_presentation_components(
            object,
            crate::presentation_revisions::component_changes(
                None,
                Some(&ComponentDesc::Transform(desc.local_transform)),
            ),
            false,
            None,
        );
        Ok(object)
    }

    pub(crate) fn live_object(&self, handle: ObjectHandle) -> Result<&Object, WorldError> {
        if handle.0.world != self.identity {
            return Err(WorldError::WrongWorld);
        }
        self.objects
            .get(handle.0)
            .ok_or(WorldError::StaleObject(handle))
    }

    /// Whether `handle` names a live object of this world, without building its snapshot.
    pub fn object_alive(&self, handle: ObjectHandle) -> bool {
        self.live_object(handle).is_ok()
    }

    pub fn object(&self, handle: ObjectHandle) -> Result<ObjectSnapshot, WorldError> {
        let object = self.live_object(handle)?;
        Ok(ObjectSnapshot {
            handle,
            name: object.name.clone(),
            tag: object.tag.clone(),
            layer: object.layer,
            active: object.active,
            transform: object.transform,
            local_transform: self.local_transform(handle)?,
        })
    }

    /// The name of a live object, without copying it.
    pub(crate) fn object_name(&self, handle: ObjectHandle) -> Result<&str, WorldError> {
        Ok(&self.live_object(handle)?.name)
    }

    /// The layer of a live object.
    pub(crate) fn object_layer(&self, handle: ObjectHandle) -> Result<u8, WorldError> {
        Ok(self.live_object(handle)?.layer)
    }

    /// Moves the object to `layer`, one of Unity's 32 layers.
    pub fn set_layer(&mut self, handle: ObjectHandle, layer: u8) -> Result<(), WorldError> {
        let current = self.live_object(handle)?.layer;
        if layer > 31 {
            return Err(WorldError::InvalidObject);
        }
        if current != layer {
            self.objects
                .get_mut(handle.0)
                .expect("validated object")
                .layer = layer;
            self.note_presentation_change(crate::presentation_revisions::HIERARCHY);
            self.note_presentation_event(
                handle,
                crate::presentation_revisions::PresentationKind::Render,
                false,
            );
        }
        self.note_drawables_changed();
        self.record_change(Change::Properties(handle));
        Ok(())
    }

    pub fn set_object_text(
        &mut self,
        handle: ObjectHandle,
        tag: bool,
        text: String,
    ) -> Result<(), WorldError> {
        self.live_object(handle)?;
        if text.len() > 1024 {
            return Err(WorldError::InvalidObject);
        }
        let object = self.objects.get_mut(handle.0).expect("validated object");
        if tag {
            object.tag = text;
        } else {
            object.name = text;
        }
        self.record_change(Change::Properties(handle));
        Ok(())
    }

    /// How many components this world has removed, including unwound inserts. It never decreases,
    /// so an unchanged count means every component handle that was live is still live.
    pub fn component_removals(&self) -> u64 {
        self.components.removals()
    }

    pub fn component(&self, handle: ComponentHandle) -> Result<&ComponentSnapshot, WorldError> {
        if handle.0.world != self.identity {
            return Err(WorldError::WrongWorld);
        }
        self.components
            .get(handle.0)
            .ok_or(WorldError::StaleComponent(handle))
    }

    fn duplicate_component(
        &self,
        object: ObjectHandle,
        desc: &ComponentDesc,
    ) -> Result<bool, WorldError> {
        let owner = self.live_object(object)?;
        Ok(match desc {
            ComponentDesc::Transform(_) => true,
            ComponentDesc::Sprite(_)
            | ComponentDesc::MeshRenderer(_)
            | ComponentDesc::MeshFilter(_)
            | ComponentDesc::Tilemap(_)
            | ComponentDesc::Light(_)
            | ComponentDesc::GlobalLight2d(_)
            | ComponentDesc::UniversalAdditionalCameraData(_)
            | ComponentDesc::AudioListener { .. }
            | ComponentDesc::GUILayer { .. }
            | ComponentDesc::FlareLayer { .. }
            | ComponentDesc::Animator { .. }
            | ComponentDesc::Skybox { .. }
            | ComponentDesc::ParticleSystem
            | ComponentDesc::SortingGroup(_) => self.owns_unretired(owner, desc),
            #[cfg(feature = "ui")]
            ComponentDesc::RectTransform(_)
            | ComponentDesc::Canvas(_)
            | ComponentDesc::CanvasGroup(_)
            | ComponentDesc::CanvasRenderer(_)
            | ComponentDesc::Text(_) => self.owns_unretired(owner, desc),
            ComponentDesc::Renderer { .. } => owner.renderer.is_some(),
            ComponentDesc::MeshInstance(_) => owner.mesh_instance.is_some(),
            ComponentDesc::Camera(_)
            | ComponentDesc::ShadowCaster2d
            | ComponentDesc::Script { .. }
            | ComponentDesc::Collider2d(_) => false,
            ComponentDesc::Body2d(_) => self.owns_unretired(owner, desc),
        })
    }

    /// Whether `owner` has a component of `desc`'s kind that is not already retiring. Walks the
    /// owner's own components, so the cost does not depend on the size of the world.
    fn owns_unretired(&self, owner: &Object, desc: &ComponentDesc) -> bool {
        owner.components.iter().any(|handle| {
            !self.lifetime.components.contains(handle)
                && self.components.get(handle.0).is_some_and(|c| {
                    std::mem::discriminant(&c.desc) == std::mem::discriminant(desc)
                })
        })
    }

    pub fn add_component(
        &mut self,
        object: ObjectHandle,
        mut desc: ComponentDesc,
    ) -> Result<ComponentHandle, WorldError> {
        self.ensure_allocation_allowed()?;
        self.live_object(object)?;
        desc.validate()?;
        self.validate_physics_material(&desc)?;
        self.validate_sprite_material(&desc, None)?;
        desc.register_presentation()?;
        let duplicate = self.duplicate_component(object, &desc)?;
        if duplicate {
            return Err(WorldError::InvalidComponent(ComponentError::Duplicate));
        }
        let handle = ComponentHandle(self.components.vacancy(self.identity)?);
        if matches!(desc, ComponentDesc::Renderer { .. }) {
            self.objects
                .get_mut(object.0)
                .expect("validated object")
                .renderer = Some(handle);
        }
        if matches!(desc, ComponentDesc::MeshInstance(_)) {
            self.objects
                .get_mut(object.0)
                .expect("validated object")
                .mesh_instance = Some(handle);
        }
        let script = matches!(desc, ComponentDesc::Script { .. });
        self.note_drawable_edit(None, desc.draw_input());
        self.physics_population.note_stored(&desc);
        self.graphics.ui_parts_epoch += 1;
        self.objects
            .get_mut(object.0)
            .expect("validated object")
            .components
            .push(handle);
        self.components.insert(
            handle.0,
            ComponentSnapshot {
                handle,
                object,
                desc,
            },
        );
        self.register_component_lifetime(handle, object, script);
        self.note_component_added(handle);
        let desc = &self.component(handle).expect("validated component").desc;
        let changes = crate::presentation_revisions::component_changes(None, Some(desc));
        let channel = crate::presentation_revisions::component_channel(desc);
        let camera = matches!(
            desc,
            ComponentDesc::Camera(_) | ComponentDesc::UniversalAdditionalCameraData(_)
        );
        self.note_presentation_components(object, changes, false, channel);
        if camera {
            self.note_camera_selection_changed();
        }
        Ok(handle)
    }

    fn register_component_lifetime(
        &mut self,
        handle: ComponentHandle,
        object: ObjectHandle,
        script: bool,
    ) {
        if script {
            self.mark_unsettled(object);
            self.lifecycle
                .register(handle, crate::lifecycle::ScriptState::default());
        }
        if self.lifetime.objects.contains(&object) {
            self.lifetime.components.insert(handle);
        }
    }

    pub fn set_component(
        &mut self,
        handle: ComponentHandle,
        mut desc: ComponentDesc,
    ) -> Result<(), WorldError> {
        let old = self.component(handle)?;
        desc.validate()?;
        self.validate_physics_material(&desc)?;
        self.validate_sprite_material(&desc, Some(&old.desc))?;
        desc.register_presentation()?;
        if std::mem::discriminant(&old.desc) != std::mem::discriminant(&desc) {
            return Err(WorldError::InvalidComponent(ComponentError::KindMismatch));
        }
        let shifts = self.follow_shifts(handle, &desc)?;
        self.replace_component(handle, &desc);
        for (transform, value) in shifts {
            self.replace_component(transform, &ComponentDesc::Transform(value));
        }
        Ok(())
    }

    fn replace_component(&mut self, handle: ComponentHandle, desc: &ComponentDesc) {
        let after = desc.draw_input();
        let before = &self.component(handle).expect("validated component").desc;
        let changed = before != desc;
        let revisions = crate::presentation_revisions::component_changes(Some(before), Some(desc));
        let channel = changed
            .then(|| crate::presentation_revisions::component_channel(desc))
            .flatten();
        if let (ComponentDesc::Light(old), ComponentDesc::Light(new)) = (before, desc)
            && old.settings != new.settings
        {
            self.note_light_settings_changed();
        }
        let previous = self
            .components
            .replace_desc(handle.0, desc)
            .expect("validated component");
        let before = previous.draw_input();
        self.note_drawable_edit(before, after);
        self.note_component_replaced(handle, previous);
        let object = self.component(handle).expect("validated component").object;
        let stored = &self.component(handle).expect("validated component").desc;
        let camera = matches!(
            stored,
            ComponentDesc::Camera(_) | ComponentDesc::UniversalAdditionalCameraData(_)
        );
        self.note_presentation_components(object, revisions, false, channel);
        // An identical write changes no observable, so it must not drop the cached camera
        // selection; every camera mutation reaches the feed only through this `changed` gate.
        if camera && changed {
            self.note_camera_selection_changed();
        }
    }

    pub(crate) fn note_camera_selection_changed(&mut self) {
        if self.staging.is_some() {
            self.staged_camera_selection_changed = true;
        } else {
            *self.camera_selection_cache.borrow_mut() = None;
        }
    }

    pub(crate) fn component_store(&self) -> &ComponentStore {
        &self.components
    }

    #[cfg(feature = "ui")]
    pub(crate) fn forget_material_renderers(&mut self, material: crate::graphics::MaterialId) {
        self.components.forget_material_renderers(material);
    }

    /// Removes a stored component. A handle whose component is already gone only drops its
    /// pending retirement mark: every other step reads the component by handle first, and the
    /// arena removes only the slot's current occupant.
    pub(crate) fn retire_component(&mut self, component: ComponentHandle) {
        self.graphics.ui_parts_epoch += 1;
        self.lifetime.components.remove(&component);
        self.lifecycle.remove_script(component);
        self.physics.targets.remove(&component);
        self.note_component_removed(component);
        let held = self
            .components
            .get(component.0)
            .and_then(|stored| stored.desc.draw_input());
        self.note_drawable_edit(held, None);
        if let Some(owner) = self.components.get(component.0).map(|c| c.object)
            && let Some(object) = self.objects.get_mut(owner.0)
        {
            object.components.retain(|owned| *owned != component);
        }
        if let Some(stored) = self.components.get(component.0) {
            let owner = stored.object;
            let changes =
                crate::presentation_revisions::component_changes(Some(&stored.desc), None);
            let channel = crate::presentation_revisions::component_channel(&stored.desc);
            self.physics_population.note_retired(&stored.desc);
            self.components.remove(component.0);
            self.note_presentation_components(owner, changes, true, channel);
        }
    }

    pub(crate) fn restore_component(&mut self, handle: ComponentHandle, desc: &ComponentDesc) {
        let Some(component) = self.components.get(handle.0) else {
            return;
        };
        let (owner, kind) = (component.object, desc.kind());
        self.components
            .replace_desc(handle.0, desc)
            .expect("stored component");
        if kind == ComponentKind::Transform {
            self.spatial_touch(owner);
        }
    }

    pub(crate) fn unwind_added_component(&mut self, handle: ComponentHandle) {
        let Some(component) = self.components.get(handle.0) else {
            return;
        };
        self.graphics.ui_parts_epoch += 1;
        let owner = component.object;
        if matches!(component.desc, ComponentDesc::Renderer { .. })
            && let Some(object) = self.objects.get_mut(owner.0)
        {
            object.renderer = None;
        }
        if matches!(component.desc, ComponentDesc::MeshInstance(_))
            && let Some(object) = self.objects.get_mut(owner.0)
        {
            object.mesh_instance = None;
        }
        if let Some(object) = self.objects.get_mut(owner.0) {
            object.components.retain(|owned| *owned != handle);
        }
        self.physics_population.note_retired(&component.desc);
        self.lifecycle.remove_script(handle);
        self.lifetime.components.remove(&handle);
        self.components.unwind_insert(handle.0);
    }

    /// Removes and retires only the requested component.
    pub fn remove_component(&mut self, handle: ComponentHandle) -> Result<(), WorldError> {
        self.destroy_component(handle)?;
        self.retire_component(handle);
        Ok(())
    }

    pub fn renderer(&self, object: ObjectHandle) -> Result<Option<ComponentHandle>, WorldError> {
        Ok(self.live_object(object)?.renderer)
    }

    /// Destroys and retires only the requested subtree.
    pub fn destroy_object(&mut self, handle: ObjectHandle) -> Result<(), WorldError> {
        self.destroy(handle, crate::DestroyWhen::EndOfFrame)?;
        self.retire_subtree(handle);
        Ok(())
    }

    /// The epoch an ancestry cache stamps its nodes with, which the edits that change what a
    /// node reads move.
    #[cfg(feature = "ui")]
    pub(crate) fn ui_epoch(&self) -> u64 {
        self.graphics.ui_parts_epoch
    }

    pub fn local_transform(&self, object: ObjectHandle) -> Result<LocalTransform, WorldError> {
        let handle = self.live_object(object)?.transform;
        let ComponentDesc::Transform(value) = self.component(handle)?.desc else {
            unreachable!("object transform kind is invariant")
        };
        Ok(value)
    }

    /// Replaces the object's local transform. When the translation changes, every object that
    /// follows this object, directly or transitively, is shifted by the resulting change of this
    /// object's world translation (see [`World::set_follow_target`]). All transform writes,
    /// including [`World::set_world_position`], edits and physics steps, take this path. The write
    /// and the shifts succeed or fail together.
    pub fn set_local_transform(
        &mut self,
        object: ObjectHandle,
        value: LocalTransform,
    ) -> Result<(), WorldError> {
        let handle = self.live_object(object)?.transform;
        self.set_component(handle, ComponentDesc::Transform(value))
    }

    pub fn snapshot(&self) -> WorldSnapshot {
        WorldSnapshot {
            objects: self
                .published_objects()
                .map(|handle| self.object(handle).expect("live arena entry"))
                .collect(),
            components: self.published_components().cloned().collect(),
        }
    }

    /// The handles of the live, published objects in the order `snapshot` lists them, without
    /// copying anything.
    pub fn published_objects(&self) -> impl Iterator<Item = ObjectHandle> + '_ {
        self.objects
            .iter(self.identity)
            .map(|(id, _)| ObjectHandle(id))
            .filter(|&handle| !self.is_unpublished(handle))
    }

    /// The live components of published objects in the order `snapshot` lists them, lent from
    /// the world instead of copied. A frame reads every component several times; this keeps
    /// that from copying the whole world each time.
    pub fn published_components(&self) -> impl Iterator<Item = &ComponentSnapshot> + '_ {
        let has_unpublished = self.lifecycle.unpublished.has_objects();
        self.components
            .iter(self.identity)
            .map(|(_, value)| value)
            .filter(move |value| !has_unpublished || !self.is_unpublished(value.object))
    }
}
