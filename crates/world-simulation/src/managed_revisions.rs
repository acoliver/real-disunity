use std::sync::atomic::AtomicU64;

use crate::lifetime::{OBJECT_STRIPES, object_stripe_index};
use crate::{ComponentDesc, ObjectHandle, World};

pub(crate) const READ_KINDS: usize = 11;

#[derive(Clone, Copy)]
pub(crate) enum ReadKind {
    Parent,
    Children,
    Flags,
    Enabled,
    Rect,
    Transform,
    Camera,
    Canvas,
    CanvasRenderer,
    Extent,
    // A rectangle's resolved size inputs: bumped with Extent except for changes that cannot alter
    // any size, such as moves, so cached sizes survive them.
    Size,
    // A shared counter, outside the per-object row.
    CameraLayout,
    // These publish the usual striped revisions as well as exact size invalidations.
    RectSize,
    CanvasSize,
}

const STRIPES_PER_BLOCK: usize = OBJECT_STRIPES / 16;
type RevisionRow = [AtomicU64; READ_KINDS];
type RevisionBlock = [RevisionRow; STRIPES_PER_BLOCK];

// Concatenating pairs preserves the ABI's row order with bounded array initializers.
#[repr(C)]
struct RevisionPair<T>(T, T);

impl<T> RevisionPair<T> {
    fn half(&self, second: bool) -> &T {
        if second { &self.1 } else { &self.0 }
    }
}

type Blocks2 = RevisionPair<RevisionBlock>;
type Blocks4 = RevisionPair<Blocks2>;
type Blocks8 = RevisionPair<Blocks4>;

#[repr(transparent)]
struct RevisionRows(RevisionPair<Blocks8>);

impl RevisionRows {
    const fn new() -> Self {
        const fn block() -> RevisionBlock {
            [const { [const { AtomicU64::new(0) }; READ_KINDS] }; STRIPES_PER_BLOCK]
        }
        const fn blocks2() -> Blocks2 {
            RevisionPair(block(), block())
        }
        const fn blocks4() -> Blocks4 {
            RevisionPair(blocks2(), blocks2())
        }
        const fn blocks8() -> Blocks8 {
            RevisionPair(blocks4(), blocks4())
        }
        Self(RevisionPair(blocks8(), blocks8()))
    }

    fn row(&self, index: usize) -> &RevisionRow {
        let block = index / STRIPES_PER_BLOCK;
        &self
            .0
            .half(block & 8 != 0)
            .half(block & 4 != 0)
            .half(block & 2 != 0)
            .half(block & 1 != 0)[index % STRIPES_PER_BLOCK]
    }
}

const _: () = assert!(size_of::<RevisionRows>() == OBJECT_STRIPES * size_of::<RevisionRow>());

#[repr(C)]
pub(crate) struct ManagedRevisions {
    pub(crate) shared: [AtomicU64; 2],
    pub(crate) retirements: crate::ObjectRetirements,
    rows: RevisionRows,
}

impl ManagedRevisions {
    pub(crate) const fn new() -> Self {
        Self {
            shared: [const { AtomicU64::new(0) }; 2],
            retirements: crate::ObjectRetirements::new(),
            rows: RevisionRows::new(),
        }
    }

    fn bump(&self, object: ObjectHandle, kind: ReadKind) {
        crate::presentation_revisions::bump(
            &self.rows.row(object_stripe_index(object))[kind as usize],
        );
    }

    pub(crate) fn camera_layout_changed(&self) {
        crate::presentation_revisions::bump(&self.shared[0]);
    }
}

/// What a subtree publication does about rectangle sizes.
#[derive(Clone, Copy, PartialEq, Eq)]
enum SizeChange {
    /// No size can have changed.
    None,
    /// Resolved extents can have changed, but no dimensions message is due.
    Revision,
    /// Sizes can have changed: bump the size revision and queue dimensions messages.
    Dirty,
}

impl World {
    pub(crate) fn note_managed_change(&mut self, object: ObjectHandle, kind: ReadKind) {
        let observed = self.presentation_revisions.is_some();
        #[cfg(feature = "ui")]
        let observed = observed || self.rect_size_changes.has_watches();
        if !observed {
            return;
        }
        if self.staging.is_some() {
            self.pending_managed_revisions.push((object, kind));
        } else {
            self.publish_managed_change(object, kind);
        }
    }

    pub(crate) fn publish_staged_managed_revisions(&mut self) {
        for (object, kind) in std::mem::take(&mut self.pending_managed_revisions) {
            self.publish_managed_change(object, kind);
        }
    }

    fn publish_managed_change(&mut self, object: ObjectHandle, kind: ReadKind) {
        let managed = self
            .presentation_revisions
            .map(|revisions| &revisions.managed);
        if matches!(kind, ReadKind::CameraLayout) {
            if let Some(managed) = managed {
                managed.camera_layout_changed();
            }
            return;
        }
        if matches!(kind, ReadKind::Flags | ReadKind::Extent) {
            self.publish_subtree_change(object, kind, managed, SizeChange::Dirty);
            return;
        }
        let (stripe, size_dirty) = match kind {
            ReadKind::RectSize => (ReadKind::Rect, true),
            ReadKind::CanvasSize => (ReadKind::Canvas, true),
            _ => (kind, false),
        };
        if let Some(managed) = managed {
            managed.bump(object, stripe);
        }
        if matches!(
            stripe,
            ReadKind::Rect | ReadKind::Transform | ReadKind::Canvas
        ) {
            // A canvas change that keeps every size can still change whether a rectangle is laid
            // out on a camera plane, which a resolved extent reports.
            let size = match (size_dirty, stripe) {
                (true, _) => SizeChange::Dirty,
                (false, ReadKind::Canvas) => SizeChange::Revision,
                _ => SizeChange::None,
            };
            self.publish_subtree_change(object, ReadKind::Extent, managed, size);
        }
        #[cfg(feature = "ui")]
        if matches!(stripe, ReadKind::Enabled) {
            self.rect_size_changes.mark(object, true);
        }
    }

    fn publish_subtree_change(
        &mut self,
        root: ObjectHandle,
        kind: ReadKind,
        managed: Option<&ManagedRevisions>,
        size: SizeChange,
    ) {
        let mut pending = Vec::new();
        let mut node = root;
        let mut affects_camera = false;
        loop {
            #[cfg(feature = "ui")]
            if size == SizeChange::Dirty {
                self.rect_size_changes
                    .mark(node, matches!(kind, ReadKind::Flags));
            }
            Self::publish_subtree_node(node, kind, managed, size);
            if let Some(stored) = self.objects.get(node.0) {
                pending.extend(stored.children.iter().copied());
                affects_camera |= managed.is_some() && !affects_camera && self.has_camera(stored);
            }
            let Some(next) = pending.pop() else { break };
            node = next;
        }
        if affects_camera && let Some(managed) = managed {
            managed.camera_layout_changed();
        }
    }

    fn publish_subtree_node(
        node: ObjectHandle,
        kind: ReadKind,
        managed: Option<&ManagedRevisions>,
        size: SizeChange,
    ) {
        if let Some(managed) = managed {
            managed.bump(node, kind);
            if matches!(kind, ReadKind::Flags) {
                managed.bump(node, ReadKind::Extent);
            }
            if size != SizeChange::None {
                managed.bump(node, ReadKind::Size);
            }
        }
    }

    fn has_camera(&self, object: &crate::world::Object) -> bool {
        object.components.iter().any(|&handle| {
            self.component_store()
                .get(handle.0)
                .is_some_and(|component| matches!(component.desc, ComponentDesc::Camera(_)))
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{DestroyWhen, ObjectDesc, PresentationRevisions, WorldSettings};
    use std::sync::atomic::Ordering;

    #[test]
    fn changing_camera_mask_invalidates_camera_read_and_feed_without_layout() {
        use crate::presentation_revisions::{ChangeChannels, ChangeKind, FeedChanges};

        let mut world = World::new(WorldSettings::default()).unwrap();
        let revisions = Box::leak(Box::new(PresentationRevisions::new()));
        world.observe_presentation_revisions(revisions);
        let object = world.create_object(ObjectDesc::default()).unwrap();
        let camera = world
            .add_component(
                object,
                ComponentDesc::Camera(crate::presentation::Camera::default()),
            )
            .unwrap();
        let layout_before = revisions.managed.shared[0].load(Ordering::Acquire);
        let camera_revision = revisions.managed.rows.row(object_stripe_index(object))
            [ReadKind::Camera as usize]
            .load(Ordering::Acquire);
        let cursor = world.feed_cursor();

        world
            .set_component(
                camera,
                ComponentDesc::Camera(crate::presentation::Camera {
                    culling_mask: 1,
                    ..Default::default()
                }),
            )
            .unwrap();

        assert_eq!(
            revisions.managed.shared[0].load(Ordering::Acquire),
            layout_before,
            "render-only camera settings do not invalidate rect layout"
        );
        assert!(
            revisions.managed.rows.row(object_stripe_index(object))[ReadKind::Camera as usize]
                .load(Ordering::Acquire)
                > camera_revision
        );
        assert!(matches!(
            world.feed_changes_since(cursor, ChangeChannels::CAMERA),
            FeedChanges::Changes { batch, .. }
                if batch.len() == 1 && batch[0].kind == ChangeKind::Camera
        ));
    }

    #[test]
    fn pending_subtree_destruction_invalidates_the_camera_and_reports_render_changes() {
        use crate::{PresentationChanges, PresentationCursor, PresentationKind, PresentationKinds};

        let mut world = World::new(WorldSettings::default()).unwrap();
        let revisions = Box::leak(Box::new(PresentationRevisions::new()));
        world.observe_presentation_revisions(revisions);
        let object = world.create_object(ObjectDesc::default()).unwrap();
        world
            .add_component(
                object,
                ComponentDesc::Camera(crate::presentation::Camera::default()),
            )
            .unwrap();
        world
            .add_component(
                object,
                ComponentDesc::Sprite(crate::presentation::SpriteRenderer::default()),
            )
            .unwrap();
        let PresentationChanges::Changes { cursor, .. } =
            world.changes_since(PresentationCursor::default(), PresentationKinds::ALL)
        else {
            panic!("new world should return incremental changes");
        };
        let camera =
            &revisions.managed.rows.row(object_stripe_index(object))[ReadKind::Camera as usize];
        let before = camera.load(Ordering::Acquire);
        world.destroy(object, DestroyWhen::EndOfFrame).unwrap();
        assert!(camera.load(Ordering::Acquire) > before);
        let PresentationChanges::Changes { changes, .. } =
            world.changes_since(cursor, PresentationKinds::RENDER)
        else {
            panic!("pending destruction should return incremental changes");
        };
        assert!(changes.iter().any(|change| change.object == object
            && change.kind == PresentationKind::Render
            && change.deleted));
    }

    #[cfg(feature = "ui")]
    #[test]
    fn pending_canvas_component_destruction_invalidates_each_read() {
        let mut world = World::new(WorldSettings::default()).unwrap();
        let revisions = Box::leak(Box::new(PresentationRevisions::new()));
        world.observe_presentation_revisions(revisions);
        for (desc, kind) in [
            (
                ComponentDesc::Canvas(crate::ui::Canvas::default()),
                ReadKind::Canvas,
            ),
            (
                ComponentDesc::CanvasRenderer(crate::ui::CanvasRenderer::default()),
                ReadKind::CanvasRenderer,
            ),
        ] {
            let object = world.create_object(ObjectDesc::default()).unwrap();
            let component = world.add_component(object, desc).unwrap();
            let counter = &revisions.managed.rows.row(object_stripe_index(object))[kind as usize];
            let before = counter.load(Ordering::Acquire);
            world.destroy_component(component).unwrap();
            assert!(
                counter.load(Ordering::Acquire) > before,
                "revision kind {}",
                kind as usize
            );
        }
    }
}
