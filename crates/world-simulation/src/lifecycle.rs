use crate::{ComponentHandle, FieldValue, ObjectHandle, World, WorldError};
use std::collections::BTreeMap;
use std::sync::Arc;

/// The messages whose phase candidate list `Lifecycle` keeps between phases.
const CACHED_MESSAGES: [ScriptMessage; 4] = [
    ScriptMessage::Start,
    ScriptMessage::FixedUpdate,
    ScriptMessage::Update,
    ScriptMessage::LateUpdate,
];

#[cfg(test)]
thread_local! {
    /// How many times a phase's candidate list was built.
    pub(crate) static CANDIDATE_REBUILDS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct MutationId {
    pub(crate) world: u64,
    pub(crate) sequence: usize,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ScriptMessage {
    Start,
    FixedUpdate,
    Update,
    LateUpdate,
    Coroutine(crate::CoroutineId),
    Contact2d(crate::ContactId),
    Awake,
    OnEnable,
    OnDisable,
    OnDestroy,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LifecycleWork {
    pub script: ComponentHandle,
    pub message: ScriptMessage,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum StartState {
    Pending,
    Started,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum EnteredState {
    Dormant,
    Awake,
    Enabled,
}

#[derive(Clone)]
pub(crate) struct ScriptState {
    pub start: StartState,
    pub fields: Vec<(String, FieldValue)>,
    pub enabled: bool,
    pub awake: bool,
    pub active: bool,
    pub entered: EnteredState,
    pub messages: crate::ScriptMessages,
    /// The script's execution order: scripts with a lower order receive a message first.
    pub execution_order: i32,
    /// Where the script registered among all scripts of the world. Equal orders deliver by it.
    /// Set by `Lifecycle::register`.
    pub registered: u64,
}

impl ScriptState {
    /// Applies the object's activity to the script. Returns whether the script woke, and its new
    /// activity when that changed.
    fn refresh(&mut self, in_active_hierarchy: bool) -> (bool, Option<bool>) {
        let woke = in_active_hierarchy && !self.awake;
        if woke {
            self.awake = true;
        }
        let eligible = in_active_hierarchy && self.enabled;
        let changed = (eligible != self.active).then_some(eligible);
        self.active = eligible;
        (woke, changed)
    }
}

impl Default for ScriptState {
    fn default() -> Self {
        Self {
            start: StartState::Pending,
            fields: Vec::new(),
            enabled: true,
            awake: false,
            active: false,
            entered: EnteredState::Dormant,
            messages: crate::ScriptMessages::ALL,
            execution_order: 0,
            registered: 0,
        }
    }
}

#[derive(Clone, Default)]
pub(crate) struct Lifecycle {
    pub scripts: BTreeMap<ComponentHandle, ScriptState>,
    /// Scripts registered since the scheduler last looked for new ones, in registration order.
    /// It may name scripts removed since; readers skip those.
    pub(crate) added: Vec<ComponentHandle>,
    pub(crate) mutations: BTreeMap<usize, Vec<LifecycleWork>>,
    next_sequence: usize,
    next_registration: u64,
    pub(crate) unpublished: crate::unpublished::Unpublished,
    pub cleanup: Vec<LifecycleWork>,
    /// The scripts a phase visits, kept equal to a scan of `scripts` by the methods below. Change
    /// a script's `start`, `awake`, `active`, `messages` or presence only through them.
    index: crate::phase_index::PhaseIndex,
    /// The delivery-ordered list of each message a phase caches, in `CACHED_MESSAGES` order. A
    /// list stays until something that can change it does: a script's registration, removal,
    /// index key, execution order or registration number. Those change only through the
    /// methods below, which call `forget_candidates`.
    candidates: [Option<Arc<[ComponentHandle]>>; CACHED_MESSAGES.len()],
    /// Objects the next frame start has to refresh. See `frame_rescan`.
    pub(crate) unsettled: crate::frame_rescan::Unsettled,
}

impl Lifecycle {
    /// Stores a script's state and notes it for the scheduler's next look at new scripts.
    pub(crate) fn register(&mut self, script: ComponentHandle, mut state: ScriptState) {
        self.remove_script(script);
        self.forget_candidates();
        state.registered = self.next_registration;
        self.next_registration += 1;
        self.index.add(script, crate::phase_index::Key::of(&state));
        self.scripts.insert(script, state);
        self.added.push(script);
    }

    /// Forgets a removed or retired script.
    pub(crate) fn remove_script(&mut self, script: ComponentHandle) {
        if let Some(state) = self.scripts.remove(&script) {
            self.forget_candidates();
            self.index
                .drop_entries(script, crate::phase_index::Key::of(&state));
        }
    }

    /// Changes a registered script's state and keeps the phase index equal to it. Change `start`,
    /// `awake`, `active` and `messages` only here.
    pub(crate) fn edit_script<R>(
        &mut self,
        script: ComponentHandle,
        change: impl FnOnce(&mut ScriptState) -> R,
    ) -> Option<R> {
        let state = self.scripts.get_mut(&script)?;
        let before = crate::phase_index::Key::of(state);
        let order_before = (state.execution_order, state.registered);
        let result = change(state);
        let after = crate::phase_index::Key::of(state);
        let reordered = order_before != (state.execution_order, state.registered);
        self.index.retarget(script, before, after);
        if reordered || before != after {
            self.forget_candidates();
        }
        Some(result)
    }

    /// Records that the script's `Start` was issued.
    pub(crate) fn mark_started(&mut self, script: ComponentHandle) -> Result<(), WorldError> {
        self.edit_script(script, |state| state.start = StartState::Started)
            .ok_or(WorldError::NotScript)
    }

    /// Gives a registered script the per-frame messages it defines.
    pub(crate) fn set_messages(
        &mut self,
        script: ComponentHandle,
        messages: crate::ScriptMessages,
    ) {
        self.edit_script(script, |state| state.messages = messages);
    }

    /// Gives a registered script its execution order.
    pub(crate) fn set_execution_order(&mut self, script: ComponentHandle, order: i32) {
        self.edit_script(script, |state| state.execution_order = order);
    }

    /// Puts messages in the one order every script message is delivered in: the lowest execution
    /// order first, and among equal orders the script registered first. Messages to one script
    /// keep their order. A script that is no longer registered sorts as order 0 registered first.
    pub(crate) fn sort_for_delivery<T>(
        &self,
        messages: &mut [T],
        script_of: impl Fn(&T) -> ComponentHandle,
    ) {
        // Each key is a script table lookup, so read it once per message instead of once per
        // comparison. The cached sort keeps equal keys in their original order.
        messages.sort_by_cached_key(|message| {
            self.scripts
                .get(&script_of(message))
                .map_or((0, 0), |state| (state.execution_order, state.registered))
        });
    }

    fn forget_candidates(&mut self) {
        self.candidates = Default::default();
    }

    /// The scripts a phase for `message` has to look at, in delivery order. A message the cache
    /// does not keep is built each time.
    pub(crate) fn phase_candidates(
        &mut self,
        message: crate::ScriptMessage,
    ) -> Arc<[ComponentHandle]> {
        let Some(slot) = CACHED_MESSAGES.iter().position(|&m| m == message) else {
            return self.uncached_phase_candidates(message).into();
        };
        if let Some(list) = &self.candidates[slot] {
            return Arc::clone(list);
        }
        #[cfg(test)]
        CANDIDATE_REBUILDS.with(|count| count.set(count.get() + 1));
        let list: Arc<[ComponentHandle]> = self.uncached_phase_candidates(message).into();
        self.candidates[slot] = Some(Arc::clone(&list));
        list
    }

    /// Builds the candidates from the index and the script table.
    pub(crate) fn uncached_phase_candidates(
        &self,
        message: crate::ScriptMessage,
    ) -> Vec<ComponentHandle> {
        let mut scripts = match self.index.visit(message) {
            crate::phase_index::Visit::Listed(scripts) => scripts,
            crate::phase_index::Visit::All => self.scripts.keys().copied().collect(),
        };
        self.sort_for_delivery(&mut scripts, |&script| script);
        scripts
    }

    #[cfg(test)]
    pub(crate) fn assert_index_matches_scripts(&self) {
        assert!(self.index.matches(&self.scripts), "phase index drifted");
    }
}

impl World {
    pub(crate) fn is_unpublished(&self, object: ObjectHandle) -> bool {
        self.lifecycle.unpublished.contains_object(object)
    }

    /// Immediate native ordering data. E4 invokes managed work before returning a clone.
    pub fn lifecycle_work(&self, mutation: MutationId) -> Result<&[LifecycleWork], WorldError> {
        if mutation.world != self.identity {
            return Err(WorldError::WrongMutation);
        }
        self.lifecycle
            .mutations
            .get(&mutation.sequence)
            .map(Vec::as_slice)
            .ok_or(WorldError::WrongMutation)
    }

    /// Transfers a batch to its caller and releases native ownership of its storage.
    pub fn take_lifecycle_work(
        &mut self,
        mutation: MutationId,
    ) -> Result<Vec<LifecycleWork>, WorldError> {
        if mutation.world != self.identity {
            return Err(WorldError::WrongMutation);
        }
        self.lifecycle
            .mutations
            .remove(&mutation.sequence)
            .ok_or(WorldError::WrongMutation)
    }

    pub(crate) fn reserve_mutation(&mut self) -> Result<MutationId, WorldError> {
        let sequence = self.lifecycle.next_sequence;
        self.lifecycle.next_sequence = sequence
            .checked_add(1)
            .ok_or(WorldError::CapacityExceeded(crate::LimitKind::Generation))?;
        Ok(MutationId {
            world: self.identity,
            sequence,
        })
    }

    pub fn script_ready(&self, script: ComponentHandle) -> Result<bool, WorldError> {
        self.component(script)?;
        let state = self
            .lifecycle
            .scripts
            .get(&script)
            .ok_or(WorldError::NotScript)?;
        self.state_ready(script, state)
    }

    /// Whether an enabled script is currently in its active lifecycle state.
    /// Unlike object activity alone, this becomes false before `OnDisable` runs
    /// and while destruction cleanup is pending.
    pub fn script_active_and_enabled(&self, script: ComponentHandle) -> Result<bool, WorldError> {
        self.component(script)?;
        self.lifecycle
            .scripts
            .get(&script)
            .map(|state| state.active)
            .ok_or(WorldError::NotScript)
    }

    /// `script_ready` for a script whose state the caller already holds.
    pub(crate) fn state_ready(
        &self,
        script: ComponentHandle,
        state: &ScriptState,
    ) -> Result<bool, WorldError> {
        if self.lifetime.components.contains(&script) || !state.awake || !state.active {
            return Ok(false);
        }
        self.active_in_hierarchy(self.component(script)?.object)
    }

    pub fn script_enabled(&self, script: ComponentHandle) -> Result<bool, WorldError> {
        self.component(script)?;
        self.lifecycle
            .scripts
            .get(&script)
            .map(|state| state.enabled)
            .ok_or(WorldError::NotScript)
    }

    pub fn set_script_enabled(
        &mut self,
        script: ComponentHandle,
        enabled: bool,
    ) -> Result<MutationId, WorldError> {
        let object = self.component(script)?.object;
        if !self.lifecycle.scripts.contains_key(&script) {
            return Err(WorldError::NotScript);
        }
        let changed = self.lifecycle.scripts[&script].enabled != enabled;
        let mutation = self.reserve_mutation()?;
        self.lifecycle
            .scripts
            .get_mut(&script)
            .ok_or(WorldError::NotScript)?
            .enabled = enabled;
        if changed {
            self.note_managed_change(object, crate::managed_revisions::ReadKind::Enabled);
            self.note_presentation_change(crate::presentation_revisions::ENABLED);
            self.graphics.note_unattributed_layout();
        }
        self.refresh_lifecycle(&[object], mutation);
        Ok(mutation)
    }

    pub fn take_cleanup(&mut self) -> Vec<LifecycleWork> {
        let mut work = std::mem::take(&mut self.lifecycle.cleanup);
        self.lifecycle
            .sort_for_delivery(&mut work, |work| work.script);
        work
    }

    pub(crate) fn refresh_lifecycle(&mut self, nodes: &[ObjectHandle], mutation: MutationId) {
        let mut awake = Vec::new();
        let mut transitions = Vec::new();
        for &object in nodes {
            if self.is_unpublished(object) || self.lifetime.objects.contains(&object) {
                continue;
            }
            self.refresh_object_lifecycle(object, &mut awake, &mut transitions);
        }
        self.lifecycle
            .sort_for_delivery(&mut awake, |work| work.script);
        self.lifecycle
            .sort_for_delivery(&mut transitions, |work| work.script);
        awake.extend(transitions);
        self.lifecycle.mutations.insert(mutation.sequence, awake);
    }

    fn refresh_object_lifecycle(
        &mut self,
        object: ObjectHandle,
        awake: &mut Vec<LifecycleWork>,
        transitions: &mut Vec<LifecycleWork>,
    ) {
        let Ok(active) = self.active_in_hierarchy(object) else {
            return;
        };
        for script in self.object_scripts(object) {
            let Some((woke, changed)) = self
                .lifecycle
                .edit_script(script, |state| state.refresh(active))
            else {
                continue;
            };
            if woke {
                awake.push(LifecycleWork {
                    script,
                    message: ScriptMessage::Awake,
                });
            }
            if !active {
                self.coroutines.cancel_script(script);
            }
            if let Some(eligible) = changed {
                let message = if eligible {
                    ScriptMessage::OnEnable
                } else {
                    ScriptMessage::OnDisable
                };
                transitions.push(LifecycleWork { script, message });
            }
        }
    }

    /// The object's registered, unretired scripts, in no delivery order. Reading the object's own
    /// component list keeps a refresh proportional to the objects it visits.
    fn object_scripts(&self, object: ObjectHandle) -> Vec<ComponentHandle> {
        let Ok(stored) = self.live_object(object) else {
            return Vec::new();
        };
        stored
            .components
            .iter()
            .copied()
            .filter(|script| {
                self.lifecycle.scripts.contains_key(script)
                    && !self.lifetime.components.contains(script)
                    && self.component(*script).is_ok_and(|c| c.object == object)
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use crate::{ComponentDesc, DestroyWhen, LimitKind};
    use crate::{ObjectDesc, World, WorldError, WorldSettings};

    #[test]
    fn b4_clone_batches_and_retired_script_data_are_reclaimed() {
        let mut world = World::new(WorldSettings::default()).unwrap();
        let template = world.create_object(ObjectDesc::default()).unwrap();
        world
            .add_component(
                template,
                ComponentDesc::Script {
                    assembly: "Example".into(),
                    type_name: "Actor".into(),
                },
            )
            .unwrap();
        for _ in 0..128 {
            let clone = world.instantiate(template, None).unwrap();
            assert_eq!(world.take_lifecycle_work(clone.mutation).unwrap().len(), 2);
            world.destroy(clone.root, DestroyWhen::EndOfFrame).unwrap();
            assert_eq!(world.take_cleanup().len(), 2);
            world.finish_phase();
            assert!(world.lifecycle.mutations.is_empty());
            assert_eq!(world.lifecycle.scripts.len(), 1);
        }
    }

    #[test]
    fn b4_exhausted_sequences_fail_before_mutating_activation() {
        let mut world = World::new(WorldSettings::default()).unwrap();
        let object = world.create_object(ObjectDesc::default()).unwrap();
        world.lifecycle.next_sequence = usize::MAX;
        assert_eq!(
            world.set_active(object, false),
            Err(WorldError::CapacityExceeded(LimitKind::Generation))
        );
        assert!(world.object(object).unwrap().active);
        assert!(world.lifecycle.mutations.is_empty());
    }

    #[test]
    fn b4_consumed_batches_do_not_retain_world_history() {
        let mut world = World::new(WorldSettings::default()).unwrap();
        let object = world.create_object(ObjectDesc::default()).unwrap();
        let outstanding = world.set_active(object, true).unwrap();
        for _ in 0..1024 {
            let mutation = world.set_active(object, true).unwrap();
            assert!(world.take_lifecycle_work(mutation).unwrap().is_empty());
            assert_eq!(
                world.lifecycle_work(mutation),
                Err(WorldError::WrongMutation)
            );
            world.finish_phase();
            assert_eq!(world.lifecycle.mutations.len(), 1);
        }
        assert!(world.take_lifecycle_work(outstanding).unwrap().is_empty());
        assert!(world.lifecycle.mutations.is_empty());
        let next = world.set_active(object, false).unwrap();
        assert_ne!(next, outstanding);
        assert_eq!(
            world.take_lifecycle_work(outstanding),
            Err(WorldError::WrongMutation)
        );
        assert!(world.take_lifecycle_work(next).unwrap().is_empty());
    }
}
