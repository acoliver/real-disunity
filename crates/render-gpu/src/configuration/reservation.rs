use super::{AllocationBudgetPolicy, AllocationSet, Configuration, ConfigurationError, total};
use std::sync::Arc;

/// Admission owned by external work or a resident resource, independent of target generations.
#[derive(Debug)]
pub struct AllocationReservation(Arc<AllocationSet>);

impl AllocationReservation {
    /// The descriptor bytes this reservation holds on a device with `limits`.
    ///
    /// # Errors
    /// Fails when a descriptor is invalid for those limits.
    pub fn bytes(&self, limits: &wgpu::Limits) -> Result<u64, &'static str> {
        self.0.validate(limits)
    }
}

impl<T> Configuration<T> {
    /// Admits storage without replacing the current value or changing its generation.
    /// With `pending_policy`, admission is checked against the budget a pending replacement will
    /// install, and the current budget is left unchanged until that replacement is exchanged.
    pub fn reserve<E>(
        &mut self,
        limits: &wgpu::Limits,
        allocations: AllocationSet,
        pending_policy: Option<AllocationBudgetPolicy>,
    ) -> Result<AllocationReservation, ConfigurationError<E>> {
        let mut admitted = self.reserve_each(limits, vec![allocations], pending_policy)?;
        Ok(admitted.pop().expect("one reservation for one set"))
    }

    /// Admits several sets as one request, as [`Self::reserve`] does, and returns a reservation
    /// for each in order, so that their owners can release them separately. A refusal reserves
    /// none of them.
    pub fn reserve_each<E>(
        &mut self,
        limits: &wgpu::Limits,
        allocations: Vec<AllocationSet>,
        pending_policy: Option<AllocationBudgetPolicy>,
    ) -> Result<Vec<AllocationReservation>, ConfigurationError<E>> {
        self.collect();
        let retained: Vec<_> = self
            .reservations
            .iter()
            .filter_map(std::sync::Weak::upgrade)
            .collect();
        let required = total(
            allocations
                .iter()
                .chain(std::iter::once(&self.allocations))
                .chain(self.retired.iter().map(|old| &old.allocations))
                .chain(retained.iter().map(AsRef::as_ref)),
            limits,
        )
        .map_err(ConfigurationError::Invalid)?;
        let budget = pending_policy.unwrap_or(self.policy).resolve(required)?;
        if pending_policy.is_none() {
            self.budget = budget;
        }
        let admitted: Vec<_> = allocations
            .into_iter()
            .map(|set| AllocationReservation(Arc::new(set)))
            .collect();
        self.reservations
            .extend(admitted.iter().map(|held| Arc::downgrade(&held.0)));
        Ok(admitted)
    }
}
