//! Ownership of the frozen size/copy result and the one delivered delta base.
use worldrunner_world_simulation::graphics::{RevisionedSnapshot, SectionRevisions, snapshot_wire};

use crate::errors::AbiError;

#[derive(Default)]
pub(crate) struct SnapshotDelivery {
    serial: u64,
    base: Option<(u64, SectionRevisions)>,
    pending: Option<PendingTake>,
    replay: Option<FrozenTake>,
}

struct PendingTake {
    frozen: FrozenTake,
    encoded: Option<(u64, Vec<u8>)>,
}

struct FrozenTake {
    serial: u64,
    take: RevisionedSnapshot,
}

impl SnapshotDelivery {
    pub(crate) fn advance(&mut self) {
        if self.pending.take().is_some() {
            self.base = None;
        }
        self.replay = None;
    }

    pub(super) fn prepare(
        &mut self,
        applied: u64,
        take: impl FnOnce() -> Result<RevisionedSnapshot, AbiError>,
    ) -> Result<&[u8], AbiError> {
        if self.pending.is_none() {
            let frozen = self.freeze(applied, take)?;
            self.pending = Some(PendingTake {
                frozen,
                encoded: None,
            });
        }
        let pending = self
            .pending
            .as_mut()
            .expect("snapshot pending after prepare");
        if !pending
            .encoded
            .as_ref()
            .is_some_and(|(request, _)| *request == applied)
        {
            let base = self.base.as_ref().filter(|(serial, _)| *serial == applied);
            let bytes = super::graphics_snapshot::measured("snapshot_encode", || {
                pending.frozen.encode(applied, base)
            })?;
            pending.encoded = Some((applied, bytes));
        }
        Ok(&pending
            .encoded
            .as_ref()
            .expect("snapshot encoded after prepare")
            .1)
    }

    fn freeze(
        &mut self,
        applied: u64,
        take: impl FnOnce() -> Result<RevisionedSnapshot, AbiError>,
    ) -> Result<FrozenTake, AbiError> {
        let replay = self.replay.take();
        if applied == snapshot_wire::COMPLETE_TAKE
            && let Some(frozen) = replay
        {
            return Ok(frozen);
        }
        let serial = self.serial + 1;
        if serial == snapshot_wire::COMPLETE_TAKE {
            return Err(AbiError::Message("graphics take serial exhausted".into()));
        }
        self.serial = serial;
        Ok(FrozenTake {
            serial,
            take: take()?,
        })
    }

    pub(super) fn copied(&mut self, applied: u64) {
        let frozen = self
            .pending
            .take()
            .expect("snapshot copied after prepare")
            .frozen;
        if applied == 0 {
            self.base = None;
            self.replay = None;
        } else {
            self.base = Some((frozen.serial, frozen.take.revisions));
            self.replay = Some(frozen);
        }
    }
}

impl FrozenTake {
    fn encode(
        &self,
        applied: u64,
        base: Option<&(u64, SectionRevisions)>,
    ) -> Result<Vec<u8>, AbiError> {
        let bytes = if applied == 0 {
            snapshot_wire::encode(&self.take.snapshot)
        } else {
            snapshot_wire::encode_take(
                &self.take,
                self.serial,
                base.map(|(serial, revisions)| (*serial, revisions)),
            )
        };
        bytes.map_err(|error| AbiError::Message(error.to_string()))
    }
}
