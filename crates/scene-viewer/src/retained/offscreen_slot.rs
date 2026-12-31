use std::fmt::Display;
use std::sync::{Arc, OnceLock};
use worldrunner_render_gpu::flight::CompletionTicket;

#[derive(Clone, Debug, Eq, PartialEq)]
enum Outcome<T> {
    Replaced,
    Refused(Arc<str>),
    Cancelled,
    Enqueued(T),
}

#[derive(Debug)]
pub enum OffscreenOutcome {
    /// The offer has not settled, whether queued or taken.
    Pending,
    /// A later queued offer replaced this one before it was taken.
    Replaced,
    /// Frame encoding or submission refused the taken offer.
    Refused(Arc<str>),
    /// The queued or in-progress offer was dropped before settlement.
    Cancelled,
    /// The offer was encoded into this submission. The GPU may still be executing it.
    Enqueued(CompletionTicket),
}

/// Observes whether offered offscreen work reached a viewer submission.
pub struct OffscreenReceipt(Arc<OnceLock<Outcome<CompletionTicket>>>);

impl OffscreenReceipt {
    /// Returns the offer's current outcome, which remains pending until settled.
    pub fn outcome(&self) -> OffscreenOutcome {
        match self.0.get() {
            None => OffscreenOutcome::Pending,
            Some(Outcome::Replaced) => OffscreenOutcome::Replaced,
            Some(Outcome::Refused(reason)) => OffscreenOutcome::Refused(Arc::clone(reason)),
            Some(Outcome::Cancelled) => OffscreenOutcome::Cancelled,
            Some(Outcome::Enqueued(ticket)) => OffscreenOutcome::Enqueued(ticket.clone()),
        }
    }
}

pub(super) struct Receipt<T>(Arc<OnceLock<Outcome<T>>>);

impl Receipt<CompletionTicket> {
    pub(super) fn into_public(self) -> OffscreenReceipt {
        OffscreenReceipt(self.0)
    }
}

pub(crate) struct Settlement<T> {
    outcome: Arc<OnceLock<Outcome<T>>>,
}

impl<T: Clone> Settlement<T> {
    pub(crate) fn finish<E: Display>(
        settlement: Option<Self>,
        result: Result<T, E>,
    ) -> Result<T, E> {
        if let Some(settlement) = settlement {
            match &result {
                Ok(ticket) => {
                    let _ = settlement.outcome.set(Outcome::Enqueued(ticket.clone()));
                }
                Err(error) => {
                    let _ = settlement
                        .outcome
                        .set(Outcome::Refused(Arc::from(error.to_string())));
                }
            }
            drop(settlement);
        }
        result
    }
}

impl<T> Drop for Settlement<T> {
    fn drop(&mut self) {
        let _ = self.outcome.set(Outcome::Cancelled);
    }
}

pub(crate) struct OffscreenSlot<P, T> {
    pending: Option<(P, Settlement<T>)>,
    closed: bool,
}

impl<P, T> Default for OffscreenSlot<P, T> {
    fn default() -> Self {
        Self {
            pending: None,
            closed: false,
        }
    }
}

impl<P, T> OffscreenSlot<P, T> {
    pub(crate) fn map_packet<Q>(self, convert: impl FnOnce(P) -> Q) -> OffscreenSlot<Q, T> {
        OffscreenSlot {
            pending: self
                .pending
                .map(|(packet, settlement)| (convert(packet), settlement)),
            closed: self.closed,
        }
    }

    pub(super) fn offer(&mut self, packet: P) -> Receipt<T> {
        let outcome = Arc::new(OnceLock::new());
        let settlement = Settlement {
            outcome: Arc::clone(&outcome),
        };
        if !self.closed
            && let Some((_packet, replaced)) = self.pending.replace((packet, settlement))
        {
            let _ = replaced.outcome.set(Outcome::Replaced);
        }
        Receipt(outcome)
    }

    /// Drop an unsubmitted packet and settle its receipt without closing the next frame.
    pub(super) fn cancel_pending(&mut self) {
        self.pending = None;
    }

    pub(super) fn close(&mut self) {
        self.closed = true;
        self.cancel_pending();
    }

    /// Moves the offer out into a slot of its own, leaving this one empty but as closed as it was.
    pub(super) fn take_offer(&mut self) -> Self {
        Self {
            pending: self.pending.take(),
            closed: false,
        }
    }

    /// Moves `from`'s offer here as a later offer would, replacing an offer no frame took.
    pub(super) fn hand_over(&mut self, from: &mut Self) {
        if let Some(offer) = from.pending.take() {
            if self.closed {
                return;
            }
            if let Some((_packet, replaced)) = self.pending.replace(offer) {
                let _ = replaced.outcome.set(Outcome::Replaced);
            }
        }
    }

    pub(crate) fn is_some(&self) -> bool {
        self.pending.is_some()
    }

    pub(crate) fn is_none(&self) -> bool {
        self.pending.is_none()
    }

    pub(crate) fn as_ref(&self) -> Option<&P> {
        self.pending.as_ref().map(|(packet, _)| packet)
    }

    pub(crate) fn take(&mut self) -> (Option<P>, Option<Settlement<T>>) {
        match self.pending.take() {
            Some((packet, settlement)) => (Some(packet), Some(settlement)),
            None => (None, None),
        }
    }

    /// Restores work after an unsubmitted capacity refusal without settling its receipt.
    pub(crate) fn put_back(&mut self, packet: P, settlement: Settlement<T>) {
        if self.closed {
            drop((packet, settlement));
            return;
        }
        if let Some((newer_packet, newer_settlement)) = self.pending.take() {
            let _ = settlement.outcome.set(Outcome::Replaced);
            self.pending = Some((newer_packet, newer_settlement));
            return;
        }
        self.pending = Some((packet, settlement));
    }
}

#[cfg(test)]
mod tests {
    use super::{OffscreenSlot, Outcome, Settlement};
    use std::sync::Arc;

    #[test]
    fn replacement_marks_previous_offer_even_for_equal_packets() {
        let mut slot = OffscreenSlot::<u8, u8>::default();
        let old = slot.offer(7);
        let latest = slot.offer(7);
        assert_eq!(old.0.get(), Some(&Outcome::Replaced));
        assert!(latest.0.get().is_none());
        assert_eq!(slot.as_ref(), Some(&7));
    }

    #[test]
    fn offer_waits_for_take_before_settlement() {
        let mut slot = OffscreenSlot::<u8, u8>::default();
        let receipt = slot.offer(3);
        assert!(slot.is_some());
        assert!(receipt.0.get().is_none());
        let (packet, settlement) = slot.take();
        assert_eq!(packet, Some(3));
        assert!(settlement.is_some());
        assert!(slot.is_none());
        assert!(receipt.0.get().is_none());
        Settlement::finish(settlement, Ok::<_, &str>(9)).unwrap();
        assert_eq!(receipt.0.get(), Some(&Outcome::Enqueued(9)));
    }

    #[test]
    fn late_success_only_settles_the_taken_offer() {
        let mut slot = OffscreenSlot::<u8, u8>::default();
        let taken = slot.offer(1);
        let (_, settlement) = slot.take();
        let next = slot.offer(2);
        assert_eq!(Settlement::finish(None, Ok::<_, &str>(77)), Ok(77));
        assert!(taken.0.get().is_none());
        assert!(next.0.get().is_none());
        assert_eq!(Settlement::finish(settlement, Ok::<_, &str>(11)), Ok(11));
        assert_eq!(taken.0.get(), Some(&Outcome::Enqueued(11)));
        assert!(next.0.get().is_none());
        let (packet, settlement) = slot.take();
        assert_eq!(packet, Some(2));
        assert_eq!(Settlement::finish(settlement, Ok::<_, &str>(12)), Ok(12));
        assert_eq!(next.0.get(), Some(&Outcome::Enqueued(12)));
        assert_eq!(taken.0.get(), Some(&Outcome::Enqueued(11)));
    }

    #[test]
    fn dropping_pending_or_in_progress_work_cancels_its_receipt() {
        let pending = {
            let mut slot = OffscreenSlot::<u8, u8>::default();
            slot.offer(1)
        };
        assert_eq!(pending.0.get(), Some(&Outcome::Cancelled));

        let mut slot = OffscreenSlot::<u8, u8>::default();
        let receipt = slot.offer(2);
        let (_, settlement) = slot.take();
        drop(settlement);
        assert_eq!(receipt.0.get(), Some(&Outcome::Cancelled));
    }

    #[test]
    fn closing_cancels_untaken_and_late_offers_without_revoking_a_ticket() {
        let mut slot = OffscreenSlot::<u8, u8>::default();
        let enqueued = slot.offer(1);
        let (_, settlement) = slot.take();
        Settlement::finish(settlement, Ok::<_, &str>(9)).unwrap();
        let queued = slot.offer(2);
        slot.close();
        let late = slot.offer(3);
        assert_eq!(enqueued.0.get(), Some(&Outcome::Enqueued(9)));
        assert_eq!(queued.0.get(), Some(&Outcome::Cancelled));
        assert_eq!(late.0.get(), Some(&Outcome::Cancelled));
        assert!(slot.is_none());
    }

    #[test]
    fn put_back_keeps_the_receipt_pending_until_later_success() {
        let mut slot = OffscreenSlot::<u8, u8>::default();
        let receipt = slot.offer(5);
        let (packet, settlement) = slot.take();
        slot.put_back(packet.unwrap(), settlement.unwrap());
        assert!(receipt.0.get().is_none());
        let (packet, settlement) = slot.take();
        assert_eq!(packet, Some(5));
        Settlement::finish(settlement, Ok::<_, &str>(9)).unwrap();
        assert!(matches!(
            receipt.outcome(),
            super::OffscreenOutcome::Enqueued(9)
        ));
    }

    #[test]
    fn put_back_replaces_old_work_when_a_newer_offer_is_queued() {
        let mut slot = OffscreenSlot::<u8, u8>::default();
        let older = slot.offer(4);
        let (packet, settlement) = slot.take();
        let newer = slot.offer(8);
        slot.put_back(packet.unwrap(), settlement.unwrap());
        assert!(matches!(older.outcome(), super::OffscreenOutcome::Replaced));
        assert!(matches!(newer.outcome(), super::OffscreenOutcome::Pending));
        assert_eq!(slot.as_ref(), Some(&8));
    }

    #[test]
    fn put_back_into_closed_slot_cancels_the_returned_work() {
        let mut slot = OffscreenSlot::<u8, u8>::default();
        let receipt = slot.offer(3);
        let (packet, settlement) = slot.take();
        slot.close();
        slot.put_back(packet.unwrap(), settlement.unwrap());
        assert!(matches!(
            receipt.outcome(),
            super::OffscreenOutcome::Cancelled
        ));
        assert!(slot.is_none());
    }

    #[test]
    fn finish_preserves_the_original_error() {
        let mut slot = OffscreenSlot::<u8, u8>::default();
        let receipt = slot.offer(4);
        let (_, settlement) = slot.take();
        let error = Arc::<str>::from("original");
        let result = Settlement::finish(settlement, Err(error.clone()));
        assert_eq!(result, Err(error.clone()));
        assert_eq!(receipt.0.get(), Some(&Outcome::Refused(error)));
        assert!(slot.take().1.is_none(), "refused packet cannot replay");
    }

    #[test]
    fn declined_settings_drop_queued_packet_and_settle_receipt() {
        let mut slot = OffscreenSlot::<u8, u8>::default();
        let receipt = slot.offer(42);
        slot.cancel_pending();
        assert_eq!(receipt.0.get(), Some(&Outcome::Cancelled));
        assert!(slot.is_none());

        let next = slot.offer(99);
        let (packet, settlement) = slot.take();
        assert_eq!(packet, Some(99));
        Settlement::finish(settlement, Ok::<_, &str>(100)).unwrap();
        assert_eq!(next.0.get(), Some(&Outcome::Enqueued(100)));
    }
}
