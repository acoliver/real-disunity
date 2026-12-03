use std::collections::HashSet;
use std::sync::Arc;

use worldrunner_render_post::contracts::RasterId;

use crate::{
    arena::ProgramArena,
    offscreen::{AdmittedOffscreen, PendingOffscreen},
};

struct Token;

pub(crate) struct IdentityToken(Arc<Token>);

/// Opaque identity captured when the original pending packet is armed.
#[derive(Clone)]
pub struct PendingOffscreenIdentity(Arc<Token>);

/// The first positional difference between original operations and the admitted packet.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct OperationRosterMismatch {
    /// Position in the original typed operation sequence.
    pub original_index: usize,
    /// Original ID at that position, if the original sequence has an entry.
    pub original: Option<RasterId>,
    /// ID compiled at that position, if admission has an entry.
    pub admitted: Option<RasterId>,
}

/// Frozen producer IDs and identities appended by native readback calls.
#[derive(Clone, Debug)]
pub(crate) struct OriginalOperationRoster {
    producer: Arc<[(usize, RasterId)]>,
    readbacks: Vec<(usize, RasterId)>,
    seen: HashSet<(&'static str, u32, u32)>,
}

/// A verified operation position in the original producer and its admitted packet.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AdmittedRosterEntry {
    /// Checked index in the complete original typed sequence.
    pub original_index: usize,
    /// The operation identity at that index.
    pub id: RasterId,
    /// Zero-based order among native readback copies, or `None` for a frozen producer operation.
    pub readback_order: Option<usize>,
}

impl OriginalOperationRoster {
    pub(crate) fn freeze(ids: impl IntoIterator<Item = RasterId>) -> Option<Self> {
        let mut entries = Vec::new();
        let mut seen = HashSet::new();
        for (index, id) in ids.into_iter().enumerate() {
            if !seen.insert((id.stage.name, id.stage.level, id.occurrence)) {
                return None;
            }
            entries.push((index, id));
        }
        Some(Self {
            producer: entries.into(),
            readbacks: Vec::new(),
            seen,
        })
    }

    pub(crate) fn record_readback(&mut self, id: RasterId) -> bool {
        let index = self.producer.len() + self.readbacks.len();
        if id.stage.name != "offscreen readback"
            || id.stage.level != 0
            || id.occurrence != u32::try_from(index).unwrap_or(u32::MAX)
            || !self
                .seen
                .insert((id.stage.name, id.stage.level, id.occurrence))
        {
            return false;
        }
        self.readbacks.push((index, id));
        true
    }

    fn entries(&self) -> impl Iterator<Item = AdmittedRosterEntry> + '_ {
        self.producer
            .iter()
            .map(|(original_index, id)| AdmittedRosterEntry {
                original_index: *original_index,
                id: *id,
                readback_order: None,
            })
            .chain(self.readbacks.iter().enumerate().map(
                |(readback_order, (original_index, id))| AdmittedRosterEntry {
                    original_index: *original_index,
                    id: *id,
                    readback_order: Some(readback_order),
                },
            ))
    }

    fn compare(
        &self,
        admitted: impl Iterator<Item = RasterId>,
    ) -> Result<(), OperationRosterMismatch> {
        let actual: Vec<_> = admitted.collect();
        let expected: Vec<_> = self.entries().collect();
        let length = expected.len().max(actual.len());
        for index in 0..length {
            let original = expected.get(index).map(|entry| entry.id);
            let admitted = actual.get(index).copied();
            if original != admitted {
                return Err(OperationRosterMismatch {
                    original_index: index,
                    original,
                    admitted,
                });
            }
        }
        Ok(())
    }
}

impl PendingOffscreen {
    /// Attaches one stable identity to this packet. A second attempt permanently invalidates it.
    pub fn attach_identity(&mut self) -> Option<PendingOffscreenIdentity> {
        if self.paired_identity.is_some() || self.paired_identity_fault {
            self.paired_identity_fault = true;
            return None;
        }

        let token = Arc::new(Token);
        self.paired_identity = Some(IdentityToken(Arc::clone(&token)));
        Some(PendingOffscreenIdentity(token))
    }
}

impl PendingOffscreenIdentity {
    /// Matches the original moved packet against its independent arena fixture.
    #[must_use]
    pub fn matches(
        &self,
        packet: &PendingOffscreen,
        device: &wgpu::Device,
        authority: &worldrunner_render_gpu::submission::SubmissionAuthority,
        arena: &ProgramArena,
    ) -> bool {
        let Some(identity) = packet.paired_identity.as_ref() else {
            return false;
        };
        if packet.paired_identity_fault || !Arc::ptr_eq(&self.0, &identity.0) {
            return false;
        }
        packet.device == *device
            && packet.authority.same_authority(authority)
            && packet.lease.same_owner(&arena.lease())
            && arena.lease().check().is_ok()
            && packet.lease.check().is_ok()
    }

    /// Compares the exact admitted packet's compiled IDs with the producer's frozen original
    /// roster. It does not inspect bindings or execute operations.
    pub fn compare_admitted_roster(
        &self,
        admitted: &AdmittedOffscreen,
    ) -> Result<(), OperationRosterMismatch> {
        self.admitted_roster_join(admitted).map(|_| ())
    }

    /// Returns the verified original-to-admitted ordering, including native readback copy order.
    /// The result is produced only when the identity and every admitted ID match.
    pub fn admitted_roster_join(
        &self,
        admitted: &AdmittedOffscreen,
    ) -> Result<Vec<AdmittedRosterEntry>, OperationRosterMismatch> {
        let token_matches = admitted
            .paired_identity
            .as_ref()
            .is_some_and(|identity| Arc::ptr_eq(&self.0, &identity.0));
        if admitted.paired_identity_fault || !token_matches {
            return Err(OperationRosterMismatch {
                original_index: 0,
                original: None,
                admitted: None,
            });
        }
        let roster = admitted
            .original_roster
            .as_ref()
            .ok_or(OperationRosterMismatch {
                original_index: 0,
                original: None,
                admitted: None,
            })?;
        roster.compare(admitted.compiled.ids())?;
        Ok(roster.entries().collect())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use worldrunner_render_post::StageId;

    fn id(stage: &'static str, occurrence: u32) -> RasterId {
        RasterId::new(StageId::new(stage, 0), occurrence)
    }

    #[test]
    fn roster_comparison_detects_loss_and_reordering_at_the_original_index() {
        let original = OriginalOperationRoster::freeze([id("clear", 0), id("camera", 1)]).unwrap();

        assert_eq!(
            original.compare([id("clear", 0)].into_iter()),
            Err(OperationRosterMismatch {
                original_index: 1,
                original: Some(id("camera", 1)),
                admitted: None,
            })
        );
        assert_eq!(
            original.compare([id("camera", 1), id("clear", 0)].into_iter()),
            Err(OperationRosterMismatch {
                original_index: 0,
                original: Some(id("clear", 0)),
                admitted: Some(id("camera", 1)),
            })
        );
    }

    #[test]
    fn roster_freeze_rejects_duplicate_ids_and_preserves_source_indices() {
        let roster = OriginalOperationRoster::freeze([id("clear", 0), id("camera", 1)]).unwrap();
        assert_eq!(
            roster.producer.as_ref(),
            &[(0, id("clear", 0)), (1, id("camera", 1))]
        );
        assert!(OriginalOperationRoster::freeze([id("clear", 0), id("clear", 0)]).is_none());
    }

    #[test]
    fn roster_accepts_only_authenticated_append_after_the_frozen_prefix() {
        let prefix = [id("clear", 0), id("camera", 1)];
        let readback = id("offscreen readback", 2);
        let mut roster = OriginalOperationRoster::freeze(prefix).unwrap();
        assert!(roster.record_readback(readback));
        assert_eq!(
            roster.compare([prefix[0], prefix[1], readback].into_iter()),
            Ok(())
        );
        assert_eq!(
            roster.entries().collect::<Vec<_>>(),
            vec![
                AdmittedRosterEntry {
                    original_index: 0,
                    id: prefix[0],
                    readback_order: None,
                },
                AdmittedRosterEntry {
                    original_index: 1,
                    id: prefix[1],
                    readback_order: None,
                },
                AdmittedRosterEntry {
                    original_index: 2,
                    id: readback,
                    readback_order: Some(0),
                },
            ]
        );

        for invalid in [
            vec![prefix[0], prefix[1], id("other", 2)],
            vec![prefix[0], prefix[1], id("offscreen readback", 3)],
            vec![prefix[0], prefix[1], readback, readback],
            vec![prefix[0], readback, prefix[1]],
            vec![prefix[0], prefix[1]],
            vec![prefix[1], prefix[0], readback],
        ] {
            assert!(roster.compare(invalid.into_iter()).is_err());
        }
    }

    #[test]
    fn roster_rejects_duplicate_or_nonsequential_authenticated_readbacks() {
        let mut roster = OriginalOperationRoster::freeze([id("clear", 0)]).unwrap();
        let first = id("offscreen readback", 1);
        let second = id("offscreen readback", 2);
        assert!(roster.record_readback(first));
        assert!(roster.record_readback(second));
        assert!(!roster.record_readback(first));
        assert!(!roster.record_readback(id("other", 3)));
        assert_eq!(
            roster.compare([id("clear", 0), first, second].into_iter()),
            Ok(())
        );
        assert!(
            roster
                .compare([id("clear", 0), second, first].into_iter())
                .is_err()
        );
    }
}
