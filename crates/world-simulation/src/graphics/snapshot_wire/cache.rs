use std::collections::{BTreeMap, BTreeSet};

use super::{
    CachedSection, DeltaEntry, DeltaKind, GraphicsSnapshot, check_renderer_sets, delta,
    frame::{Frame, Tag},
    sections,
};

/// The last applied take. The typed section Arcs are shared with readers; the wire index
/// retains table dependencies and lets the codec validate a Same entry before applying it.
#[derive(Default)]
pub struct SnapshotCache {
    serial: u64,
    wire: BTreeMap<Tag, CachedSection>,
    snapshot: GraphicsSnapshot,
}

impl SnapshotCache {
    /// Serial of the last successfully decoded take, or zero for an empty cache.
    pub fn serial(&self) -> u64 {
        self.serial
    }

    /// Revision of a section in the applied take.
    pub fn revision(&self, tag: Tag) -> Option<u64> {
        self.wire.get(&tag).map(|section| section.revision)
    }

    /// Applies a delta transactionally and shares its decoded sections with the caller.
    ///
    /// # Errors
    /// A bad base, bad revision, or invalid frame leaves the previous take untouched.
    pub fn apply(&mut self, bytes: &[u8]) -> Result<GraphicsSnapshot, DeltaKind> {
        self.apply_frame(&delta::parse(bytes)?)
    }

    /// Applies a base-0 frame after a refused delta.
    ///
    /// # Errors
    /// Rejects malformed or non-complete frames without changing the cache.
    pub fn apply_complete(&mut self, bytes: &[u8]) -> Result<GraphicsSnapshot, DeltaKind> {
        let delta = delta::parse(bytes)?;
        if delta.base_serial != 0 {
            return Err(DeltaKind::WrongSerial);
        }
        self.apply_frame(&delta)
    }

    fn apply_frame(
        &mut self,
        delta: &super::DeltaFrame<&[u8]>,
    ) -> Result<GraphicsSnapshot, DeltaKind> {
        let wire = delta.reconcile(self.serial, &self.wire)?;
        let changed: BTreeSet<_> = delta
            .entries
            .iter()
            .filter_map(|entry| match entry {
                DeltaEntry::Full { tag, .. } => Some(*tag),
                DeltaEntry::Same { .. } => None,
            })
            .collect();
        let snapshot = if delta.base_serial == 0 {
            GraphicsSnapshot::default()
        } else {
            self.snapshot.clone()
        };
        let snapshot = sections::read_updated(Frame::from_delta(&wire), snapshot, &changed)?;
        check_renderer_sets(&snapshot)?;
        self.wire = wire;
        self.snapshot = snapshot.clone();
        self.serial = delta.take_serial;
        Ok(snapshot)
    }
}
