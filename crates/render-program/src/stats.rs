//! Counts of what a runtime has built, for tests that prove a steady state builds nothing.

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

/// How many objects a [`ProgramRuntime`](crate::runtime::ProgramRuntime) has created since it was
/// made.
///
/// Every field only rises. A cost test takes a snapshot, runs a frame and compares: a field that
/// did not move means the frame built none of that object. A cache hit builds nothing, and a call
/// that fails before it creates the object does not count it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct RuntimeStats {
    /// Shader modules compiled. Stages of one source share one, whatever their entry points, stage
    /// kinds and overrides.
    pub modules_built: u64,
    /// Render and compute pipelines created. Equal programs, state and targets share one.
    pub pipelines_built: u64,
    /// Compatible pipeline requests reused from the runtime caches.
    pub pipeline_hits: u64,
    /// Offscreen constant blocks packed from property values.
    pub blocks_packed: u64,
    /// Offscreen constant blocks reused from retained packed bytes.
    pub blocks_reused: u64,
    /// Offscreen draw plans selected from their inputs.
    pub plans_selected: u64,
    /// Offscreen draw selections reused from a previous build.
    pub plans_reused: u64,
    /// Immutable draw geometry descriptions built.
    pub geometry_described: u64,
    /// Attachment view descriptions built.
    pub attachments_described: u64,
    /// Draw resource read descriptions built.
    pub reads_described: u64,
    /// Current checked texture and buffer views requested from the frame tracker.
    pub tracker_views_registered: u64,
    /// Content keys computed for render pipeline requests. A program computes the key of each
    /// distinct request once; a request repeated in later frames reuses it.
    pub pipeline_keys_computed: u64,
    /// Bind groups created. A set that a lender binds (an external set) never adds to this.
    pub bind_groups_built: u64,
    /// Reusable bind group sets prepared ahead of any draw by `prepare_set`. Each also adds its
    /// bind group to `bind_groups_built`; a draw that binds a prepared set adds neither.
    pub sets_prepared: u64,
    /// Draws prepared, whether by `prepare_draw`, a material, an admission or
    /// `prepare_imported_draw`, or a checked offscreen draw built at finish.
    pub draws_prepared: u64,
    /// Checked bind groups reused during offscreen finish.
    pub offscreen_group_hits: u64,
    /// Growths of the backing allocation for the ordered offscreen operation list.
    pub offscreen_operation_list_growths: u64,
    /// Checked draw payloads reused during offscreen finish, bypassing prototype lookup.
    pub offscreen_draw_hits: u64,
    /// Staging buffers made for block-image transfers: one for the first transfer and another
    /// only when a later transfer needs more room than the one held.
    pub transfer_buffers_built: u64,
    /// Offscreen draw lists replayed whole from the previous build: nothing of them was planned,
    /// packed or finished again.
    pub lists_replayed: u64,
    /// Offscreen draw lists planned from their inputs.
    pub lists_built: u64,
    /// Draws inside the lists that replayed.
    pub draws_replayed: u64,
    /// Records whose retained recipe was replayed. Records inside a replayed list are counted by
    /// `lists_replayed` instead.
    pub recipes_replayed: u64,
    /// Records planned from their inputs.
    pub recipes_rebuilt: u64,
    /// Camera passes planned from their inputs.
    pub camera_passes_rebuilt: u64,
}

/// The runtime's counters. They are atomic so that counting needs only a shared reference, as
/// bind groups are built under one.
#[derive(Debug, Default)]
pub(crate) struct Counters {
    modules: AtomicU64,
    module_nanos: AtomicU64,
    pipeline_nanos: AtomicU64,
    pipelines: AtomicU64,
    pipeline_hits: AtomicU64,
    blocks_packed: AtomicU64,
    blocks_reused: AtomicU64,
    plans_selected: AtomicU64,
    plans_reused: AtomicU64,
    geometry_described: AtomicU64,
    attachments_described: AtomicU64,
    reads_described: AtomicU64,
    tracker_views_registered: AtomicU64,
    profile_pipeline_cache: AtomicBool,
    pipeline_keys: AtomicU64,
    bind_groups: AtomicU64,
    sets: AtomicU64,
    draws: AtomicU64,
    offscreen_group_hits: AtomicU64,
    offscreen_operation_list_growths: AtomicU64,
    offscreen_draw_hits: AtomicU64,
    transfer_buffers: AtomicU64,
    lists_replayed: AtomicU64,
    lists_built: AtomicU64,
    draws_replayed: AtomicU64,
    recipes_replayed: AtomicU64,
    recipes_rebuilt: AtomicU64,
    camera_passes_rebuilt: AtomicU64,
}

impl Counters {
    pub(crate) fn module_built(&self, elapsed: std::time::Duration) {
        add_time(&self.module_nanos, elapsed);
        self.modules.fetch_add(1, Ordering::Relaxed);
    }

    pub(crate) fn pipeline_built(&self, elapsed: std::time::Duration) {
        add_time(&self.pipeline_nanos, elapsed);
        self.pipelines.fetch_add(1, Ordering::Relaxed);
    }

    pub(crate) fn pipeline_hit(&self) {
        if self.profiling_pipeline_cache() {
            self.pipeline_hits.fetch_add(1, Ordering::Relaxed);
        }
    }

    #[cfg(feature = "unity")]
    pub(crate) fn blocks_packed(&self) {
        self.blocks_packed.fetch_add(1, Ordering::Relaxed);
    }

    #[cfg(feature = "unity")]
    pub(crate) fn plans_selected(&self) {
        self.plans_selected.fetch_add(1, Ordering::Relaxed);
    }

    #[cfg(feature = "unity")]
    pub(crate) fn blocks_reused(&self) {
        self.blocks_reused.fetch_add(1, Ordering::Relaxed);
    }

    #[cfg(feature = "unity")]
    pub(crate) fn plans_reused(&self) {
        self.plans_reused.fetch_add(1, Ordering::Relaxed);
    }

    #[cfg(feature = "unity")]
    pub(crate) fn geometry_described(&self, count: u64) {
        self.geometry_described.fetch_add(count, Ordering::Relaxed);
    }

    #[cfg(feature = "unity")]
    pub(crate) fn attachments_described(&self, count: u64) {
        self.attachments_described
            .fetch_add(count, Ordering::Relaxed);
    }

    #[cfg(feature = "unity")]
    pub(crate) fn reads_described(&self, count: u64) {
        self.reads_described.fetch_add(count, Ordering::Relaxed);
    }

    #[cfg(feature = "unity")]
    pub(crate) fn tracker_views_registered(&self, count: u64) {
        self.tracker_views_registered
            .fetch_add(count, Ordering::Relaxed);
    }

    pub(crate) fn profile_pipeline_cache(&self, enabled: bool) {
        self.profile_pipeline_cache
            .store(enabled, Ordering::Relaxed);
    }

    pub(crate) fn profiling_pipeline_cache(&self) -> bool {
        self.profile_pipeline_cache.load(Ordering::Relaxed)
    }

    pub(crate) fn pipeline_key_computed(&self) {
        self.pipeline_keys.fetch_add(1, Ordering::Relaxed);
    }

    pub(crate) fn bind_group_built(&self) {
        self.bind_groups.fetch_add(1, Ordering::Relaxed);
    }

    pub(crate) fn set_prepared(&self) {
        self.sets.fetch_add(1, Ordering::Relaxed);
    }

    pub(crate) fn draw_prepared(&self) {
        self.draws.fetch_add(1, Ordering::Relaxed);
    }

    #[cfg(feature = "unity")]
    pub(crate) fn offscreen_group_hit(&self) {
        self.offscreen_group_hits.fetch_add(1, Ordering::Relaxed);
    }

    #[cfg(feature = "unity")]
    pub(crate) fn offscreen_draw_hit(&self) {
        self.offscreen_draw_hits.fetch_add(1, Ordering::Relaxed);
    }

    #[cfg(feature = "unity")]
    pub(crate) fn offscreen_operation_list_grew(&self) {
        self.offscreen_operation_list_growths
            .fetch_add(1, Ordering::Relaxed);
    }

    #[cfg(feature = "unity")]
    pub(crate) fn lists_built(&self, lists: usize) {
        self.lists_built
            .fetch_add(u64::try_from(lists).unwrap_or(u64::MAX), Ordering::Relaxed);
    }

    #[cfg(feature = "unity")]
    pub(crate) fn lists_replayed(&self, lists: usize, draws: usize) {
        self.lists_replayed
            .fetch_add(u64::try_from(lists).unwrap_or(u64::MAX), Ordering::Relaxed);
        self.draws_replayed
            .fetch_add(u64::try_from(draws).unwrap_or(u64::MAX), Ordering::Relaxed);
    }

    #[cfg(feature = "unity")]
    pub(crate) fn recipes_counted(&self, replayed: usize, rebuilt: usize, passes_rebuilt: usize) {
        let count = |counter: &AtomicU64, value: usize| {
            counter.fetch_add(u64::try_from(value).unwrap_or(u64::MAX), Ordering::Relaxed);
        };
        count(&self.recipes_replayed, replayed);
        count(&self.recipes_rebuilt, rebuilt);
        count(&self.camera_passes_rebuilt, passes_rebuilt);
    }

    pub(crate) fn transfer_buffer_built(&self) {
        self.transfer_buffers.fetch_add(1, Ordering::Relaxed);
    }

    pub(crate) fn build_times(&self) -> [std::time::Duration; 2] {
        [&self.module_nanos, &self.pipeline_nanos]
            .map(|nanos| std::time::Duration::from_nanos(nanos.load(Ordering::Relaxed)))
    }

    pub(crate) fn snapshot(&self) -> RuntimeStats {
        RuntimeStats {
            modules_built: self.modules.load(Ordering::Relaxed),
            pipelines_built: self.pipelines.load(Ordering::Relaxed),
            pipeline_hits: self.pipeline_hits.load(Ordering::Relaxed),
            blocks_packed: self.blocks_packed.load(Ordering::Relaxed),
            blocks_reused: self.blocks_reused.load(Ordering::Relaxed),
            plans_selected: self.plans_selected.load(Ordering::Relaxed),
            plans_reused: self.plans_reused.load(Ordering::Relaxed),
            geometry_described: self.geometry_described.load(Ordering::Relaxed),
            attachments_described: self.attachments_described.load(Ordering::Relaxed),
            reads_described: self.reads_described.load(Ordering::Relaxed),
            tracker_views_registered: self.tracker_views_registered.load(Ordering::Relaxed),
            pipeline_keys_computed: self.pipeline_keys.load(Ordering::Relaxed),
            bind_groups_built: self.bind_groups.load(Ordering::Relaxed),
            sets_prepared: self.sets.load(Ordering::Relaxed),
            draws_prepared: self.draws.load(Ordering::Relaxed),
            offscreen_group_hits: self.offscreen_group_hits.load(Ordering::Relaxed),
            offscreen_operation_list_growths: self
                .offscreen_operation_list_growths
                .load(Ordering::Relaxed),
            offscreen_draw_hits: self.offscreen_draw_hits.load(Ordering::Relaxed),
            transfer_buffers_built: self.transfer_buffers.load(Ordering::Relaxed),
            lists_replayed: self.lists_replayed.load(Ordering::Relaxed),
            lists_built: self.lists_built.load(Ordering::Relaxed),
            draws_replayed: self.draws_replayed.load(Ordering::Relaxed),
            recipes_replayed: self.recipes_replayed.load(Ordering::Relaxed),
            recipes_rebuilt: self.recipes_rebuilt.load(Ordering::Relaxed),
            camera_passes_rebuilt: self.camera_passes_rebuilt.load(Ordering::Relaxed),
        }
    }
}

fn add_time(counter: &AtomicU64, elapsed: std::time::Duration) {
    counter.fetch_add(
        u64::try_from(elapsed.as_nanos()).unwrap_or(u64::MAX),
        Ordering::Relaxed,
    );
}
