//! Pending writes for mesh buffers whose layout stays resident across content changes.

use std::sync::Arc;

use worldrunner_render_post::StageId;
use worldrunner_render_post::contracts::{AllocationKey, RasterId, TypedOperation, TypedWork};

use crate::offscreen::mesh_hold::Hold;

use super::error::OffscreenError;
use super::tracker::Tracker;

pub(super) struct PendingWrite {
    pub(super) bytes: Arc<[u8]>,
    pub(super) hold: Hold,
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
