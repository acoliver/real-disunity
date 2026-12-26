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

    /// Admits several sets as one request and returns a reservation for each in input order.
    /// A refusal admits none of the sets, while successful reservations can be released
    /// independently.
    pub fn reserve_each<E>(
        &mut self,
        limits: &wgpu::Limits,
        allocations: Vec<AllocationSet>,
        pending_policy: Option<AllocationBudgetPolicy>,
    ) -> Result<Vec<AllocationReservation>, ConfigurationError<E>> {
        self.reserve_sets(limits, allocations, pending_policy, true)
    }

    /// Holds an edit's sets together. Its upload performs device admission.
    pub fn reserve_each_within_budget<E>(
        &mut self,
        limits: &wgpu::Limits,
        allocations: Vec<AllocationSet>,
    ) -> Result<Vec<AllocationReservation>, ConfigurationError<E>> {
        self.reserve_sets(limits, allocations, None, false)
    }

    fn reserve_sets<E>(
        &mut self,
        limits: &wgpu::Limits,
        allocations: Vec<AllocationSet>,
        pending_policy: Option<AllocationBudgetPolicy>,
        check_device: bool,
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
        if check_device {
            self.reserve_generation(&allocations, limits)
                .map_err(ConfigurationError::Memory)?;
        }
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

    /// Admits storage against the configured budget only. The caller's own upload checks the
    /// device's capacity, so that a device refusal keeps the upload's error.
    ///
    /// # Errors
    /// Fails when the allocations are invalid or the budget cannot hold them.
    pub fn reserve_within_budget<E>(
        &mut self,
        limits: &wgpu::Limits,
        allocations: AllocationSet,
    ) -> Result<AllocationReservation, ConfigurationError<E>> {
        let mut admitted = self.reserve_each_within_budget(limits, vec![allocations])?;
        Ok(admitted.pop().expect("one reservation for one set"))
    }
}
