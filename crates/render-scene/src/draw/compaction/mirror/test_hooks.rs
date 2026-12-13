//! Test-only hooks of this module's types, kept out of the production impls.

use super::*;

impl Snapshot {
    /// Batches whose ranges hold content.
    pub fn batches(&self) -> usize {
        self.held.len()
    }
}

impl Mirror {
    pub fn scans(&self) -> usize {
        self.scans.load()
    }

    pub fn checked(&self) -> usize {
        self.checked.load()
    }

    pub fn snapshot(&self) -> Snapshot {
        let committed = Arc::clone(&self.committed.read());
        let identity = |buffer: &Arc<Tracked<Buffer>>| Arc::as_ptr(buffer) as usize;
        Snapshot {
            layout: committed.layout.clone(),
            held: committed.held.clone(),
            buffers: committed.buffers.as_ref().map(|buffers| {
                [
                    Some(identity(&buffers.current)),
                    buffers.previous.as_ref().map(identity),
                    buffers.skin.as_ref().map(identity),
                ]
            }),
        }
    }
}

/// What a test can compare of a mirror state: its layout, what each range holds, and which
/// buffers back it.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct Snapshot {
    pub(super) layout: Layout,
    pub(super) held: BTreeMap<BatchKey, Held>,
    pub(super) buffers: Option<[Option<usize>; 3]>,
}
