use super::{CaptureEvent, CaptureRequestError, Captures, RetainedCaptureOutcome, RetainedEvent};
use std::collections::VecDeque;
use std::sync::{
    Arc,
    atomic::{AtomicU64, Ordering},
};

/// Moves from the renderer to main with the image. Conversion to a driver event and
/// destruction of an undelivered packet both release the same reservation.
pub(crate) struct CaptureDelivery {
    pub(crate) event: CaptureEvent,
    _charge: Option<Charge>,
}

struct Charge {
    total: Arc<AtomicU64>,
    bytes: u64,
}

impl Drop for Charge {
    fn drop(&mut self) {
        self.total.fetch_sub(self.bytes, Ordering::AcqRel);
    }
}

impl CaptureDelivery {
    pub(crate) fn into_event(self) -> RetainedEvent {
        let event = self.event;
        RetainedEvent::Capture {
            id: event.id,
            generation: event.generation,
            outcome: event.outcome,
        }
    }
}

impl Captures {
    pub(super) fn reserved_bytes(
        &self,
        excluding: Option<u64>,
    ) -> Result<u64, CaptureRequestError> {
        self.reservations
            .iter()
            .filter(|(id, _)| Some(**id) != excluding)
            .try_fold(
                self.in_transit.load(Ordering::Acquire),
                |sum, (_, bytes)| sum.checked_add(*bytes),
            )
            .ok_or(CaptureRequestError::InvalidRecipe)
    }

    pub(crate) fn resize_reservation(
        &mut self,
        id: u64,
        size: impl Into<crate::capture_pool::CaptureExtents>,
        limit: u64,
    ) -> Result<(), CaptureRequestError> {
        let Some(recipe) = self.recipes.get(&id) else {
            return Ok(());
        };
        let other = self.reserved_bytes(Some(id))?;
        let required = recipe.pool_bytes(size, limit, other)?;
        self.reservations.insert(id, required);
        Ok(())
    }

    #[cfg(test)]
    pub(crate) fn take_event(&mut self) -> Option<RetainedEvent> {
        self.take_finished().map(CaptureDelivery::into_event)
    }

    fn take_finished(&mut self) -> Option<CaptureDelivery> {
        let event = self.events.pop_front()?;
        let id = event.id;
        self.outstanding.remove(&id).expect("outstanding capture");
        #[cfg(feature = "test-support")]
        self.display_diagnostics.remove(&id);
        #[cfg(all(test, feature = "test-support"))]
        self.paired_plain.remove(&id);
        self.recipes.remove(&id);
        self.geometry.remove(&id);
        let charge = match (&event.outcome, self.reservations.remove(&id)) {
            (RetainedCaptureOutcome::RecipeCompleted { .. }, Some(bytes)) => {
                // Only this owner transfers already admitted bytes. Main can only release them.
                self.in_transit.fetch_add(bytes, Ordering::AcqRel);
                Some(Charge {
                    total: Arc::clone(&self.in_transit),
                    bytes,
                })
            }
            _ => None,
        };
        Some(CaptureDelivery {
            event,
            _charge: charge,
        })
    }

    pub(crate) fn hand_over_events(&mut self, main: &mut VecDeque<CaptureDelivery>) {
        while let Some(event) = self.take_finished() {
            main.push_back(event);
        }
    }
}
