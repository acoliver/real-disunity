use std::sync::atomic::{AtomicU64, Ordering};

use crate::managed_revisions::{ManagedRevisions, ReadKind};
use crate::{ComponentDesc, World};

#[path = "presentation_ui_channel.rs"]
mod ui_channel;

const CHANGE_LOG_LIMIT: usize = 4096;

/// The presentation dependency category affected by an object mutation.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum PresentationKind {
    Hierarchy = 0,
    Activity = 1,
    Enabled = 2,
    Rect = 3,
    Transform = 4,
    Render = 5,
}

/// A set of categories requested from the change ledger.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PresentationKinds(u8);

impl PresentationKinds {
    pub const ALL: Self = Self((1 << 6) - 1);
    pub const RENDER: Self = Self(1 << PresentationKind::Render as u8);

    pub const fn from_kind(kind: PresentationKind) -> Self {
        Self(1 << kind as u8)
    }

    fn includes(self, kind: PresentationKind) -> bool {
        self.0 & (1 << kind as u8) != 0
    }
}

/// A consumer-owned position in the world change ledger.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct PresentationCursor(pub u64);

/// A changed object or a tombstone for an object that was destroyed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PresentationChange {
    pub revision: u64,
    pub object: crate::ObjectHandle,
    pub kind: PresentationKind,
    pub deleted: bool,
}

/// Independent cursor for a world-scoped, typed change-feed consumer.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct FeedCursor {
    world: u64,
    revision: u64,
}

/// Typed channels available to incremental world consumers.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ChangeChannels(u16);

impl ChangeChannels {
    pub const ALL: Self = Self(u16::MAX);
    pub const OBJECT: Self = Self(1 << 0);
    pub const TRANSFORM: Self = Self(1 << 1);
    pub const RENDERER: Self = Self(1 << 2);
    pub const LIGHT: Self = Self(1 << 3);
    pub const CAMERA: Self = Self(1 << 4);
    pub const UI: Self = Self(1 << 5);

    fn includes(self, kind: ChangeKind) -> bool {
        self.0 & kind.channel().0 != 0
    }
}

/// Semantic category in the world feed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ChangeKind {
    Object,
    Transform,
    Renderer,
    Light,
    Camera,
    Ui,
}

impl ChangeKind {
    fn channel(self) -> ChangeChannels {
        match self {
            Self::Object => ChangeChannels::OBJECT,
            Self::Transform => ChangeChannels::TRANSFORM,
            Self::Renderer => ChangeChannels::RENDERER,
            Self::Light => ChangeChannels::LIGHT,
            Self::Camera => ChangeChannels::CAMERA,
            Self::Ui => ChangeChannels::UI,
        }
    }
}

/// Whether a row is live, awaiting phase retirement, or has been retired.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ChangeState {
    Live,
    Pending,
    Retired,
}

/// Coalesced feed row keyed by the generation-bearing object handle.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FeedChange {
    pub object: crate::ObjectHandle,
    pub kind: ChangeKind,
    pub state: ChangeState,
}

/// A typed delta, or a request to rebuild after a gap or world replacement.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FeedChanges {
    Changes {
        cursor: FeedCursor,
        batch: Vec<FeedChange>,
    },
    FullResync {
        cursor: FeedCursor,
    },
}

/// Incremental changes, or a signal that the consumer must rebuild its cache.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PresentationChanges {
    Changes {
        cursor: PresentationCursor,
        changes: Vec<PresentationChange>,
    },
    FullResync {
        cursor: PresentationCursor,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum PresentationEventKind {
    General(PresentationKind),
    UiRows,
}

impl PresentationEventKind {
    fn kind(self) -> PresentationKind {
        match self {
            Self::General(kind) => kind,
            Self::UiRows => PresentationKind::Render,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct LoggedChange {
    pub(crate) change: Option<PresentationChange>,
    revision: u64,
    object: crate::ObjectHandle,
    deleted: bool,
    channel: ChangeKind,
    #[cfg(feature = "ui")]
    ui_rows: bool,
}

pub(crate) type PresentationChangeLog = std::collections::VecDeque<LoggedChange>;

impl World {
    pub fn feed_cursor(&self) -> FeedCursor {
        FeedCursor {
            world: self.identity,
            revision: self.next_presentation_change,
        }
    }

    pub fn feed_changes_since(&self, cursor: FeedCursor, channels: ChangeChannels) -> FeedChanges {
        let current = self.feed_cursor();
        let wrong_world = cursor.world != 0 && cursor.world != self.identity;
        let gap = self
            .presentation_change_log
            .front()
            .is_some_and(|entry| cursor.revision.saturating_add(1) < entry.revision);
        if wrong_world || cursor.revision > current.revision || gap {
            return FeedChanges::FullResync { cursor: current };
        }
        let mut batch = Vec::<FeedChange>::new();
        for entry in self
            .presentation_change_log
            .iter()
            .filter(|entry| entry.revision > cursor.revision)
        {
            let (kind, state) = classify(self, entry);
            if !channels.includes(kind) {
                continue;
            }
            let change = FeedChange {
                object: entry.object,
                kind,
                state,
            };
            if let Some(existing) = batch
                .iter_mut()
                .find(|old| old.object == change.object && old.kind == change.kind)
            {
                existing.state = change.state;
            } else {
                batch.push(change);
            }
        }
        FeedChanges::Changes {
            cursor: current,
            batch,
        }
    }
}

fn classify(world: &World, entry: &LoggedChange) -> (ChangeKind, ChangeState) {
    let object = entry.object;
    (
        entry.channel,
        if entry.deleted {
            ChangeState::Retired
        } else if world.lifetime.objects.contains(&object) {
            ChangeState::Pending
        } else {
            ChangeState::Live
        },
    )
}

fn default_channel(kind: PresentationKind) -> ChangeKind {
    match kind {
        PresentationKind::Hierarchy => ChangeKind::Object,
        PresentationKind::Transform => ChangeKind::Transform,
        PresentationKind::Activity
        | PresentationKind::Enabled
        | PresentationKind::Rect
        | PresentationKind::Render => ChangeKind::Renderer,
    }
}

pub(crate) fn component_channel(desc: &ComponentDesc) -> Option<ChangeKind> {
    match desc {
        ComponentDesc::Camera(_) | ComponentDesc::UniversalAdditionalCameraData(_) => {
            Some(ChangeKind::Camera)
        }
        ComponentDesc::Light(_) | ComponentDesc::GlobalLight2d(_) => Some(ChangeKind::Light),
        ComponentDesc::Sprite(_)
        | ComponentDesc::MeshRenderer(_)
        | ComponentDesc::Renderer { .. }
        | ComponentDesc::SortingGroup(_)
        | ComponentDesc::Tilemap(_) => Some(ChangeKind::Renderer),
        _ => None,
    }
}

/// A camera anywhere in the world keeps this walk on the rare path; a world without cameras has
/// no camera in any subtree, so the count answers without touching the store.
fn camera_in_subtree(world: &World, object: crate::ObjectHandle) -> bool {
    let store = world.component_store();
    store.camera_ids().any(|id| {
        store
            .get(id)
            .is_some_and(|camera| in_subtree(world, camera.object, object))
    })
}

/// Whether `node` is `root` or reaches it through live ancestors, which is the set a descendant
/// walk from a live `root` finds. Walking up from each camera costs its depth, where walking the
/// subtree and the component store cost the whole world on every activity or hierarchy event.
fn in_subtree(world: &World, mut node: crate::ObjectHandle, root: crate::ObjectHandle) -> bool {
    if node == root {
        return true;
    }
    if !world.object_alive(root) {
        return false;
    }
    while world.object_alive(node) {
        match world.parent(node) {
            Ok(Some(parent)) if parent == root => return true,
            Ok(Some(parent)) => node = parent,
            _ => return false,
        }
    }
    false
}

impl World {
    /// Returns changes newer than `cursor`; consumers commit the returned cursor only on success.
    pub fn changes_since(
        &self,
        cursor: PresentationCursor,
        kinds: PresentationKinds,
    ) -> PresentationChanges {
        let current = PresentationCursor(self.next_presentation_change);
        if cursor.0 > current.0
            || self
                .presentation_change_log
                .front()
                .is_some_and(|entry| cursor.0.saturating_add(1) < entry.revision)
        {
            return PresentationChanges::FullResync { cursor: current };
        }
        let start = self
            .presentation_change_log
            .partition_point(|entry| entry.revision <= cursor.0);
        PresentationChanges::Changes {
            cursor: current,
            changes: self
                .presentation_change_log
                .range(start..)
                .filter_map(|entry| entry.change)
                .filter(|change| kinds.includes(change.kind))
                .collect(),
        }
    }

    /// The private mutation classification for a change returned by `changes_since`.
    #[cfg(feature = "ui")]
    pub(crate) fn is_ui_rows_change(&self, revision: u64) -> bool {
        let log = &self.presentation_change_log;
        let at = log.partition_point(|entry| entry.revision < revision);
        log.get(at)
            .is_some_and(|entry| entry.revision == revision && entry.ui_rows)
    }

    pub(crate) fn note_presentation_event(
        &mut self,
        object: crate::ObjectHandle,
        kind: PresentationKind,
        deleted: bool,
    ) {
        self.note_classified_presentation_event(
            object,
            PresentationEventKind::General(kind),
            deleted,
        );
    }

    #[cfg(feature = "ui")]
    pub(crate) fn note_ui_rows_changed(&mut self, object: crate::ObjectHandle) {
        self.note_classified_presentation_event(object, PresentationEventKind::UiRows, false);
    }

    fn note_classified_presentation_event(
        &mut self,
        object: crate::ObjectHandle,
        event: PresentationEventKind,
        deleted: bool,
    ) {
        let kind = event.kind();
        let channel = ui_channel::label(self, object, kind).unwrap_or(default_channel(kind));
        self.record_presentation_event(object, Some(event), deleted, channel);
        if matches!(
            kind,
            PresentationKind::Hierarchy | PresentationKind::Activity
        ) && camera_in_subtree(self, object)
        {
            self.record_presentation_event(object, None, deleted, ChangeKind::Camera);
        }
    }

    pub(crate) fn note_typed_presentation_event(
        &mut self,
        object: crate::ObjectHandle,
        deleted: bool,
        channel: ChangeKind,
    ) {
        self.record_presentation_event(object, None, deleted, channel);
    }

    fn record_presentation_event(
        &mut self,
        object: crate::ObjectHandle,
        event: Option<PresentationEventKind>,
        deleted: bool,
        channel: ChangeKind,
    ) {
        if self.staging.is_some() {
            self.pending_presentation_events
                .push((object, event, deleted, channel));
        } else {
            self.publish_presentation_event(object, event, deleted, channel);
        }
    }

    pub(crate) fn publish_staged_camera_selection(&mut self) {
        if std::mem::take(&mut self.staged_camera_selection_changed) {
            *self.camera_selection_cache.borrow_mut() = None;
        }
    }

    pub(crate) fn publish_staged_presentation_events(&mut self) {
        let events = std::mem::take(&mut self.pending_presentation_events);
        for (object, event, deleted, channel) in events {
            self.publish_presentation_event(object, event, deleted, channel);
        }
    }

    fn publish_presentation_event(
        &mut self,
        object: crate::ObjectHandle,
        event: Option<PresentationEventKind>,
        deleted: bool,
        channel: ChangeKind,
    ) {
        let kind = event.map(PresentationEventKind::kind);
        if let Some(kind) = kind {
            self.shadow_roster.note_object(object, kind, deleted);
        }
        self.next_presentation_change = self
            .next_presentation_change
            .checked_add(1)
            .expect("presentation change revision overflow");
        let revision = self.next_presentation_change;
        self.presentation_change_log.push_back(LoggedChange {
            change: kind.map(|kind| PresentationChange {
                revision,
                object,
                kind,
                deleted,
            }),
            revision,
            object,
            deleted,
            channel,
            #[cfg(feature = "ui")]
            ui_rows: event == Some(PresentationEventKind::UiRows),
        });
        if self.presentation_change_log.len() > CHANGE_LOG_LIMIT {
            self.presentation_change_log.pop_front();
        }
    }
}

pub(crate) const HIERARCHY: usize = 0;
pub(crate) const ACTIVITY: usize = 1;
pub(crate) const ENABLED: usize = 2;
pub(crate) const RECT: usize = 3;
pub(crate) const TRANSFORM: usize = 4;
const REVISION_KINDS: usize = 5;
const RAW_RECT: u16 = 1 << 6;
const CAMERA_CHANGE: u16 = 1 << 7;
const CANVAS_CHANGE: u16 = 1 << 8;
const CANVAS_RENDERER_CHANGE: u16 = 1 << 9;
pub(crate) const CAMERA_LAYOUT: u16 = 1 << 10;
const RECT_SIZE: u16 = 1 << 11;
const UI_ROWS: u16 = 1 << 12;
const GROUP_CHANGE: u16 = 1 << 13;

pub(crate) fn component_changes(
    before: Option<&ComponentDesc>,
    after: Option<&ComponentDesc>,
) -> u16 {
    use ComponentDesc as C;
    let enabled_changed = before.and_then(enabled) != after.and_then(enabled);
    let mut changes = 0;
    #[cfg(feature = "ui")]
    if size_inputs_changed(before, after) {
        changes |= RECT_SIZE;
    }
    if let Some(desc) = before.or(after) {
        match desc {
            C::Transform(_) if before != after => changes |= 1 << TRANSFORM,
            C::SortingGroup(_) if before != after => changes |= GROUP_CHANGE,
            #[cfg(feature = "ui")]
            C::RectTransform(_) if before != after => changes |= (1 << RECT) | RAW_RECT,
            #[cfg(feature = "ui")]
            C::Canvas(_) if before != after => changes |= (1 << RECT) | CANVAS_CHANGE,
            #[cfg(feature = "ui")]
            C::CanvasRenderer(_) if before != after => changes |= CANVAS_RENDERER_CHANGE,
            C::Camera(_) if before != after => {
                changes |= CAMERA_CHANGE;
                // Camera canvases use the stored plane size when explicit, or the camera size
                // when live. Projection-only settings remain outside retained UI layout.
                let size_changed = matches!(
                    (before, after),
                    (Some(C::Camera(a)), Some(C::Camera(b))) if a.half_height.to_bits() != b.half_height.to_bits()
                );
                if enabled_changed || size_changed {
                    changes |= (1 << RECT) | CAMERA_LAYOUT;
                }
            }
            _ => {}
        }
    }
    if enabled_changed {
        changes |= 1 << ENABLED;
    }
    if (before.is_some_and(render_component) || after.is_some_and(render_component))
        && before != after
    {
        changes |= 1 << 5;
        #[cfg(feature = "ui")]
        if !enabled_changed
            && matches!(
                (before, after),
                (Some(C::CanvasRenderer(_)), Some(C::CanvasRenderer(_)))
                    | (Some(C::Text(_)), Some(C::Text(_)))
            )
        {
            changes |= UI_ROWS;
        }
    }
    changes
}

// Pose and render settings do not enter the size calculation. Canvas presence matters even
// for a world-space canvas: it determines whether a screen canvas below it is a root.
#[cfg(feature = "ui")]
fn size_inputs_changed(before: Option<&ComponentDesc>, after: Option<&ComponentDesc>) -> bool {
    use ComponentDesc as C;
    match (before, after) {
        (Some(C::RectTransform(a)), Some(C::RectTransform(b))) => {
            a.size_delta != b.size_delta
                || a.anchor_max - a.anchor_min != b.anchor_max - b.anchor_min
        }
        (Some(C::Canvas(a)), Some(C::Canvas(b))) => {
            use crate::ui::CanvasMode::WorldSpace;
            (a.mode == WorldSpace) != (b.mode == WorldSpace) || a.scale != b.scale
        }
        _ => [before, after]
            .into_iter()
            .flatten()
            .any(|desc| matches!(desc, C::RectTransform(_) | C::Canvas(_))),
    }
}

fn render_component(desc: &ComponentDesc) -> bool {
    #[cfg(feature = "ui")]
    if matches!(
        desc,
        ComponentDesc::CanvasRenderer(_) | ComponentDesc::CanvasGroup(_) | ComponentDesc::Text(_)
    ) {
        return true;
    }
    matches!(
        desc,
        ComponentDesc::MeshRenderer(_)
            | ComponentDesc::MeshFilter(_)
            | ComponentDesc::Renderer { .. }
            | ComponentDesc::MeshInstance(_)
            | ComponentDesc::Sprite(_)
            | ComponentDesc::SortingGroup(_)
            | ComponentDesc::Tilemap(_)
    )
}

pub(crate) fn layout_presence(desc: &ComponentDesc) -> u16 {
    match desc {
        #[cfg(feature = "ui")]
        ComponentDesc::RectTransform(_) | ComponentDesc::Canvas(_) => 1 << RECT,
        ComponentDesc::Camera(_) => (1 << RECT) | CAMERA_CHANGE | CAMERA_LAYOUT,
        _ => 0,
    }
}

pub(crate) fn affects_rect_layout(changes: u16) -> bool {
    changes & ((1 << RECT) | CANVAS_CHANGE) != 0
}

pub(crate) fn pending_presence(desc: &ComponentDesc) -> u16 {
    layout_presence(desc) | pending_subtree_presence(desc)
}

pub(crate) fn pending_subtree_presence(desc: &ComponentDesc) -> u16 {
    let group_change = u16::from(matches!(desc, ComponentDesc::SortingGroup(_))) * GROUP_CHANGE;
    let read_changes = match desc {
        ComponentDesc::Camera(_) => CAMERA_CHANGE | CAMERA_LAYOUT,
        #[cfg(feature = "ui")]
        ComponentDesc::Canvas(_) => CANVAS_CHANGE | RECT_SIZE,
        #[cfg(feature = "ui")]
        ComponentDesc::CanvasRenderer(_) => CANVAS_RENDERER_CHANGE,
        _ => 0,
    };
    read_changes | pending_render_presence(desc) | group_change
}

fn pending_render_presence(desc: &ComponentDesc) -> u16 {
    // Sprite, tilemap and canvas views omit pending leaves. A pending canvas group can change tint.
    #[cfg(feature = "ui")]
    if matches!(
        desc,
        ComponentDesc::CanvasRenderer(_) | ComponentDesc::CanvasGroup(_) | ComponentDesc::Text(_)
    ) {
        return 1 << PresentationKind::Render as u8;
    }
    u16::from(matches!(
        desc,
        ComponentDesc::Sprite(_) | ComponentDesc::SortingGroup(_) | ComponentDesc::Tilemap(_)
    )) << PresentationKind::Render as u8
}

fn enabled(desc: &ComponentDesc) -> Option<bool> {
    use ComponentDesc as C;
    Some(match desc {
        C::AudioListener { enabled }
        | C::GUILayer { enabled }
        | C::FlareLayer { enabled }
        | C::Animator { enabled }
        | C::Skybox { enabled } => *enabled,
        C::Script { .. } => true, // Presence changes; the live flag is stored in Lifecycle.
        C::Camera(value) => value.enabled,
        C::Light(value) => value.enabled,
        C::GlobalLight2d(value) => value.enabled,
        C::Sprite(value) => value.enabled,
        C::Tilemap(value) => value.enabled,
        C::MeshRenderer(value) => value.switches.enabled,
        C::SortingGroup(value) => value.enabled,
        #[cfg(feature = "ui")]
        C::Canvas(value) => value.enabled,
        #[cfg(feature = "ui")]
        C::CanvasGroup(value) => value.enabled,
        #[cfg(feature = "ui")]
        C::Text(value) => value.enabled,
        _ => return None,
    })
}

fn note_managed_component_changes(world: &mut World, object: crate::ObjectHandle, changes: u16) {
    for (mask, kind) in [
        (1 << ENABLED, ReadKind::Enabled),
        (
            RAW_RECT,
            if changes & RECT_SIZE == 0 {
                ReadKind::Rect
            } else {
                ReadKind::RectSize
            },
        ),
        (1 << TRANSFORM, ReadKind::Transform),
        (CAMERA_CHANGE, ReadKind::Camera),
        (CAMERA_LAYOUT, ReadKind::CameraLayout),
        (
            CANVAS_CHANGE,
            if changes & RECT_SIZE == 0 {
                ReadKind::Canvas
            } else {
                ReadKind::CanvasSize
            },
        ),
        (CANVAS_RENDERER_CHANGE, ReadKind::CanvasRenderer),
    ] {
        if changes & mask != 0 {
            world.note_managed_change(object, kind);
        }
    }
    if changes & (1 << RECT) != 0 && changes & (RAW_RECT | CANVAS_CHANGE | CAMERA_CHANGE) == 0 {
        world.note_managed_change(object, ReadKind::Extent);
    }
}

impl World {
    pub(crate) fn note_presentation_components(
        &mut self,
        object: crate::ObjectHandle,
        changes: u16,
        deleted: bool,
        channel: Option<ChangeKind>,
    ) {
        note_managed_component_changes(self, object, changes);
        if changes & GROUP_CHANGE != 0 {
            self.note_classified_presentation_event(
                object,
                PresentationEventKind::General(PresentationKind::Activity),
                deleted,
            );
        }
        for index in ENABLED..=5 {
            if changes & (1 << index) == 0 {
                continue;
            }
            if index < REVISION_KINDS {
                self.note_presentation_change(index);
            }
            let kind = match index {
                ENABLED => PresentationKind::Enabled,
                RECT => PresentationKind::Rect,
                TRANSFORM => PresentationKind::Transform,
                5 => PresentationKind::Render,
                _ => continue,
            };
            let event = if kind == PresentationKind::Render && changes & UI_ROWS != 0 && !deleted {
                PresentationEventKind::UiRows
            } else {
                PresentationEventKind::General(kind)
            };
            self.note_classified_presentation_event(object, event, deleted);
        }
        if let Some(channel) = channel {
            self.note_typed_presentation_event(object, deleted, channel);
            if channel == ChangeKind::Light && camera_in_subtree(self, object) {
                self.note_typed_presentation_event(object, deleted, ChangeKind::Camera);
            }
        }
    }
}

/// Host-owned counters invalidating cached world presentation by mutation category.
#[repr(C)]
pub struct PresentationRevisions {
    counters: [AtomicU64; REVISION_KINDS],
    pub(crate) managed: ManagedRevisions,
}

impl PresentationRevisions {
    pub const fn new() -> Self {
        Self {
            counters: [const { AtomicU64::new(0) }; REVISION_KINDS],
            managed: ManagedRevisions::new(),
        }
    }

    /// Counters are ordered Hierarchy, Activity, Enabled, `RectTransform`, Transform.
    pub fn counters(&self) -> &[AtomicU64; REVISION_KINDS] {
        &self.counters
    }

    pub(crate) fn publish(&self, index: usize) {
        bump(&self.counters[index]);
    }

    /// Stable retirement table paired with the managed read stripes in this allocation.
    pub fn retirements(&self) -> &crate::ObjectRetirements {
        &self.managed.retirements
    }

    /// ABI table dimensions: stripe count in the low word, row width in the high word.
    pub const fn managed_dimensions() -> u64 {
        ((crate::managed_revisions::READ_KINDS as u64) << 32)
            | crate::lifetime::OBJECT_STRIPES as u64
    }

    /// Invalidates every observed category after a host resets its world cache.
    pub fn invalidate_all(&self) {
        for index in 0..REVISION_KINDS {
            self.publish(index);
        }
    }
}

pub(crate) fn bump(counter: &AtomicU64) {
    counter
        .fetch_update(Ordering::Release, Ordering::Relaxed, |value| {
            value.checked_add(1)
        })
        .expect("presentation revision overflow");
}

impl Default for PresentationRevisions {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
#[path = "presentation_revisions_tests.rs"]
mod tests;
