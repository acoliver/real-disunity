//! The cache of logical schedules and the binding tables resolved for them.
//!
//! A logical schedule is the entries, roles, occurrences, attachment resources and effects of a
//! frame. It is a function of its [`Key`] and nothing else, so it is built when the key first
//! appears and reused while it holds. A binding table is the checked views the schedule's
//! attachments select. It is a function of the allocations the frame is bound to, so each
//! schedule keeps the tables it has been resolved to in this generation, selected by [`Identity`].
use super::shape::{Identity, Shape};
use crate::compositor::order_memo::OrderMemo;
use std::sync::Arc;
use worldrunner_render_post::{AttachmentView, FeatureDeclaration, PassDeclaration, ResourceRef};

/// Distinct schedules kept. A frame that alternates between a few cascade refresh patterns or
/// between a prefix and its suffix keeps each one.
const SCHEDULES: usize = 4;
/// Binding tables kept per schedule: one per frame slot and one spare for a replaced allocation.
const BINDINGS: usize = 6;

/// What a logical schedule is a function of.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Key {
    pub shape: Shape,
    /// The passes the caller authored, with their attachments and loads.
    pub passes: Vec<PassDeclaration>,
    /// Stock authors supply a mesh alpha hint; composed callers use the pass list.
    pub mesh_alpha: Option<bool>,
    /// The declarations of the caller's own features.
    pub features: Vec<FeatureDeclaration>,
    /// The resources of the views the caller supplied, which water reads the shadow cascades from.
    pub views: Vec<ResourceRef>,
    /// Whether a shadow binding accompanies the frame, which water reads.
    pub shadow: bool,
}

/// A frame's key and the allocations it is bound to.
pub(super) struct Probe {
    pub key: Key,
    pub identity: Identity,
}

/// A binding table: the views of a schedule, resolved against one identity.
struct Binding {
    serial: u64,
    identity: Identity,
    views: Arc<Vec<AttachmentView>>,
}

struct Entry<T> {
    key: Key,
    schedule: Arc<T>,
    bindings: Vec<Binding>,
}

/// What the cache holds for a frame.
pub(super) enum Lookup<T> {
    /// A schedule and a binding table for these allocations.
    Bound {
        schedule: Arc<T>,
        views: Arc<Vec<AttachmentView>>,
        binding: u64,
    },
    /// A schedule that has not been resolved to these allocations.
    Unbound,
    Absent,
}

/// The plans the renderer has built, most recently used first.
pub(super) struct Slots<T> {
    entries: Vec<Entry<T>>,
}

impl<T> Default for Slots<T> {
    fn default() -> Self {
        Self {
            entries: Vec::new(),
        }
    }
}

/// What the cache did, for the frame statistics.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct StockPlanStatistics {
    /// Schedules built because none cached matched what decides them, and every plan of a
    /// frame that has features the host registered, which are planned each frame.
    pub rebuilds: u64,
    /// Binding tables resolved: a schedule's first, and one for each allocation set it meets
    /// that it has no table for.
    pub binding_resolutions: u64,
    /// Frames that reused a schedule and a binding table.
    pub reuses: u64,
    /// The binding table the latest frame drew with. It changes when the frame is bound to
    /// different allocations, such as another frame slot or a replaced renderer.
    pub binding: u64,
}

/// The counters of a [`PlanCache`], kept apart from its slot lists so both can be borrowed.
#[derive(Clone, Copy, Default)]
pub(super) struct Counters {
    statistics: StockPlanStatistics,
    serial: u64,
}

impl Counters {
    /// A plan built without the cache: its schedule and its binding table are both new.
    pub(super) fn uncached(&mut self) {
        self.statistics.rebuilds += 1;
        self.resolved();
    }

    pub(super) fn reused(&mut self, binding: u64) {
        self.statistics.reuses += 1;
        self.statistics.binding = binding;
    }

    fn resolved(&mut self) {
        self.serial += 1;
        self.statistics.binding_resolutions += 1;
        self.statistics.binding = self.serial;
    }
}

/// The cache of one renderer generation.
#[derive(Default)]
pub(crate) struct PlanCache {
    pub(super) frames: Slots<super::LogicalSchedule>,
    pub(super) prefixes: Slots<super::LogicalPrefix>,
    pub(super) counters: Counters,
    /// The pass orders of frames and prefixes with game passes, which are planned every time.
    pub(in crate::compositor) orders: OrderMemo,
}

impl PlanCache {
    /// Carries the logical plans, pass orders and counters across replacement. Binding tables and
    /// their texture-owning identities stay with the generation charged for the allocations.
    pub(crate) fn next_generation(&self) -> Self {
        Self {
            frames: self.frames.schedules_only(),
            prefixes: self.prefixes.schedules_only(),
            counters: self.counters,
            orders: self.orders.clone(),
        }
    }

    pub(crate) const fn statistics(&self) -> StockPlanStatistics {
        self.counters.statistics
    }
}

impl<T> Slots<T> {
    fn schedules_only(&self) -> Self {
        Self {
            entries: self
                .entries
                .iter()
                .map(|entry| Entry {
                    key: entry.key.clone(),
                    schedule: entry.schedule.clone(),
                    bindings: Vec::new(),
                })
                .collect(),
        }
    }
}

impl<T: PartialEq> Slots<T> {
    pub(super) fn lookup(&mut self, probe: &Probe) -> Lookup<T> {
        let Some(index) = self.entries.iter().position(|entry| entry.key == probe.key) else {
            return Lookup::Absent;
        };
        self.entries[..=index].rotate_right(1);
        let entry = &mut self.entries[0];
        let found = entry
            .bindings
            .iter()
            .position(|binding| binding.identity == probe.identity);
        match found {
            Some(position) => {
                entry.bindings[..=position].rotate_right(1);
                let binding = &entry.bindings[0];
                Lookup::Bound {
                    schedule: entry.schedule.clone(),
                    views: binding.views.clone(),
                    binding: binding.serial,
                }
            }
            None => Lookup::Unbound,
        }
    }

    /// Keeps a schedule built for `probe` and its binding table. A schedule equal to the one
    /// cached under the key is not a rebuild and keeps its identity.
    pub(super) fn store(
        &mut self,
        counters: &mut Counters,
        probe: Probe,
        schedule: T,
        views: Vec<AttachmentView>,
    ) -> (Arc<T>, Arc<Vec<AttachmentView>>) {
        let views = Arc::new(views);
        counters.resolved();
        let binding = Binding {
            serial: counters.serial,
            identity: probe.identity,
            views: views.clone(),
        };
        if let Some(index) = self.entries.iter().position(|entry| entry.key == probe.key) {
            self.entries[..=index].rotate_right(1);
            let entry = &mut self.entries[0];
            if *entry.schedule != schedule {
                // The key did not decide the schedule; what it missed is now part of the entry.
                counters.statistics.rebuilds += 1;
                entry.schedule = Arc::new(schedule);
                entry.bindings.clear();
            }
            entry.bindings.insert(0, binding);
            entry.bindings.truncate(BINDINGS);
            return (entry.schedule.clone(), views);
        }
        counters.statistics.rebuilds += 1;
        let schedule = Arc::new(schedule);
        self.entries.insert(
            0,
            Entry {
                key: probe.key,
                schedule: schedule.clone(),
                bindings: vec![binding],
            },
        );
        self.entries.truncate(SCHEDULES);
        (schedule, views)
    }
}

#[cfg(test)]
impl PlanCache {
    /// Observes the lifetime of the resolved table that owns an attachment for `texture`
    /// without taking another strong reference to the table or the texture.
    fn observe_binding(&self, texture: &wgpu::Texture) -> std::sync::Weak<Vec<AttachmentView>> {
        let binding = self
            .frames
            .entries
            .iter()
            .flat_map(|entry| &entry.bindings)
            .find(|binding| binding.views.iter().any(|view| view.texture() == texture))
            .expect("warmed binding owns the snapshot texture");
        Arc::downgrade(&binding.views)
    }
}

#[cfg(test)]
impl super::super::FrameRenderer {
    /// How many pass orders the renderer's plans have asked the graph for.
    pub(crate) fn computed_orders(&self) -> u64 {
        self.plan_cache.read().orders.computed()
    }

    pub(crate) fn observe_stock_binding(
        &self,
        texture: &wgpu::Texture,
    ) -> std::sync::Weak<Vec<AttachmentView>> {
        self.plan_cache.read().observe_binding(texture)
    }
}
