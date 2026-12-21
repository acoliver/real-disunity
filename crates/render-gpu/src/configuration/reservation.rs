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
        self.collect();
        let retained: Vec<_> = self
            .reservations
            .iter()
            .filter_map(std::sync::Weak::upgrade)
            .collect();
        let required = total(
            std::iter::once(&allocations)
                .chain(std::iter::once(&self.allocations))
                .chain(self.retired.iter().map(|old| &old.allocations))
                .chain(retained.iter().map(AsRef::as_ref)),
            limits,
        )
        .map_err(ConfigurationError::Invalid)?;
        let budget = pending_policy.unwrap_or(self.policy).resolve(required)?;
        self.reserve_generation(&allocations, limits)
            .map_err(ConfigurationError::Memory)?;
        if pending_policy.is_none() {
            self.budget = budget;
        }
        let reservation = AllocationReservation(Arc::new(allocations));
        self.reservations.push(Arc::downgrade(&reservation.0));
        Ok(reservation)
    }
}
