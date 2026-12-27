//! Pending writes for mesh buffers whose layout stays resident across content changes.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use worldrunner_render_post::StageId;
use worldrunner_render_post::contracts::{AllocationKey, RasterId, TypedOperation, TypedWork};

use super::error::OffscreenError;
use super::tracker::Tracker;

#[derive(Clone)]
pub(super) struct PendingWrite {
    pub(super) bytes: Arc<[u8]>,
    pub(super) submitted: Arc<AtomicBool>,
}

impl PendingWrite {
    pub(super) fn new(bytes: Arc<[u8]>) -> Self {
        Self {
            bytes,
            submitted: Arc::new(AtomicBool::new(false)),
        }
    }

    pub(super) fn is_submitted(&self) -> bool {
        self.submitted.load(Ordering::Acquire)
    }
}

pub(super) fn operation(
    tracker: &Tracker,
    key: AllocationKey,
    bytes: &Arc<[u8]>,
    index: usize,
) -> Result<TypedOperation, OffscreenError> {
    let destination = tracker.buffer_view(key, 0..bytes.len() as u64, 0)?;
    Ok(TypedOperation::new(
        RasterId::new(
            StageId::new("offscreen mesh upload", 0),
            u32::try_from(index).unwrap_or(u32::MAX),
        ),
        TypedWork::Upload {
            destination,
            bytes: bytes.to_vec(),
        },
    ))
}
