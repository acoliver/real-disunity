//! Admission before creation: the census holds the device's capacity, the bytes reserved for
//! planned resources and the bytes of live ones, and refuses by owner what does not fit.
use super::{MemoryCensus, ResourceClass, Tracked, texture_backing_bytes};
use std::sync::atomic::{AtomicU64, Ordering};

/// Device memory left to the OS, the compositor and driver overhead the census never sees.
pub const HEADROOM_BYTES: u64 = 512 * 1024 * 1024;

/// An allocation the device cannot hold beside what is live and reserved.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
#[error(
    "{owner} needs {bytes} bytes of {class:?}, but only {free} bytes of device memory are free"
)]
pub struct MemoryRefusal {
    /// Who asked: an engine subsystem or a game factory.
    pub owner: String,
    pub class: ResourceClass,
    pub bytes: u64,
    /// Bytes free when it asked.
    pub free: u64,
    /// The device rejection that caused it, when the census created the resource and the
    /// device refused it. A capacity refusal has no cause.
    #[source]
    pub cause: Option<crate::configuration::DriverAllocationError>,
}

impl MemoryRefusal {
    /// The refusal with the device rejection that caused it, for errors that carry only text.
    #[must_use]
    pub fn describe(&self) -> String {
        match &self.cause {
            Some(cause) => format!("{self}: {cause}"),
            None => self.to_string(),
        }
    }

    /// The device rejection that caused the refusal. A capacity refusal is out of memory.
    #[must_use]
    pub fn into_driver_error(self) -> crate::configuration::DriverAllocationError {
        let message = self.to_string();
        self.cause
            .unwrap_or(crate::configuration::DriverAllocationError::OutOfMemory(
                message,
            ))
    }
}

impl MemoryCensus {
    /// States the bytes the device can hold, for a host that knows the card when the adapter
    /// does not report it. It replaces the capacity derived from device-local memory.
    pub fn set_capacity(&self, bytes: u64) {
        self.stated.store(bytes, Ordering::Relaxed);
    }

    /// Capacity used for device negotiation before the submission authority exists.
    /// Zero device-local bytes means unknown. A known size up to headroom gives `Some(0)`.
    #[must_use]
    pub fn capacity_for_device_local(bytes: u64) -> Option<u64> {
        (bytes > 0).then_some(bytes.saturating_sub(HEADROOM_BYTES))
    }

    /// The bytes allocations may use: the stated capacity, or device-local memory less
    /// [`HEADROOM_BYTES`]. `None` while neither is known.
    pub fn capacity(&self) -> Option<u64> {
        let stated = self.stated.load(Ordering::Relaxed);
        if stated > 0 {
            return Some(stated);
        }
        self.device_local()
            .and_then(Self::capacity_for_device_local)
    }

    fn reserved_bytes(&self) -> std::sync::MutexGuard<'_, u128> {
        self.reserved
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    /// Capacity not held by live or reserved resources; `None` while the capacity is unknown.
    pub fn free(&self) -> Option<u64> {
        let reserved = self.reserved_bytes();
        self.free_with_reserved(*reserved)
    }

    /// Live and reserved bytes, including storage above capacity or held before it is known.
    pub fn held_bytes(&self) -> u128 {
        let reserved = self.reserved_bytes();
        self.held_with_reserved(*reserved)
    }

    fn held_with_reserved(&self, reserved: u128) -> u128 {
        // Take the locks in the same order as a reservation transfer: reserved, then live.
        let live = self.live_totals();
        reserved.saturating_add(live.total())
    }

    fn free_with_reserved(&self, reserved: u128) -> Option<u64> {
        let held = self.held_with_reserved(reserved);
        self.capacity()
            .map(|capacity| u64::try_from(u128::from(capacity).saturating_sub(held)).unwrap_or(0))
    }

    /// Whether `bytes` more fit, counting nothing: for a caller that creates the resource
    /// itself and counts it as it does.
    ///
    /// # Errors
    /// [`MemoryRefusal`] when they do not fit beside what is live and reserved.
    pub fn admits(
        &self,
        class: ResourceClass,
        owner: &str,
        bytes: u64,
    ) -> Result<(), MemoryRefusal> {
        self.admit_bytes(class, owner, bytes)
    }

    /// Admits `bytes` for `owner`, or refuses them. Admits everything while the capacity is
    /// unknown.
    pub(super) fn admit_bytes(
        &self,
        class: ResourceClass,
        owner: &str,
        bytes: u64,
    ) -> Result<(), MemoryRefusal> {
        let reserved = self.reserved_bytes();
        self.admit_with_reserved(class, owner, bytes, *reserved)
    }

    fn admit_with_reserved(
        &self,
        class: ResourceClass,
        owner: &str,
        bytes: u64,
        reserved: u128,
    ) -> Result<(), MemoryRefusal> {
        match self.free_with_reserved(reserved) {
            Some(free) if bytes > free => Err(MemoryRefusal {
                owner: owner.to_owned(),
                class,
                bytes,
                free,
                cause: None,
            }),
            _ => Ok(()),
        }
    }

    /// Holds `bytes` of `class` for `owner` before the resources exist. Competing
    /// reservations cannot claim those bytes while a resource is being created.
    ///
    /// # Errors
    /// [`MemoryRefusal`] when they do not fit beside what is live and reserved.
    pub fn reserve(
        &self,
        class: ResourceClass,
        owner: &str,
        bytes: u64,
    ) -> Result<Reservation, MemoryRefusal> {
        let mut reserved = self.reserved_bytes();
        self.admit_with_reserved(class, owner, bytes, *reserved)?;
        *reserved = reserved.saturating_add(u128::from(bytes));
        Ok(Reservation {
            census: self.clone(),
            class,
            owner: owner.to_owned(),
            held: AtomicU64::new(bytes),
        })
    }
}

/// Bytes held for an owner's planned resources until they are created or the reservation drops.
/// Creation holds the full request, including any excess, until it becomes a live entry.
/// If creation fails, the covered bytes return to this reservation and the excess is released.
#[derive(Debug)]
pub struct Reservation {
    census: MemoryCensus,
    class: ResourceClass,
    owner: String,
    held: AtomicU64,
}

impl Reservation {
    pub fn owner(&self) -> &str {
        &self.owner
    }

    /// Bytes available for another request, excluding transfers in progress.
    pub fn bytes(&self) -> u64 {
        self.held.load(Ordering::Relaxed)
    }

    /// Creates a buffer from the reserved bytes, counting it once under the reservation's
    /// owner. Only bytes beyond the remaining reservation need fresh admission.
    ///
    /// # Errors
    /// [`MemoryRefusal`] when the buffer needs more than is left of the reservation and the
    /// rest does not fit, or when the device rejects the allocation.
    pub fn create_buffer(
        &self,
        device: &wgpu::Device,
        descriptor: &wgpu::BufferDescriptor<'_>,
    ) -> Result<Tracked<wgpu::Buffer>, MemoryRefusal> {
        let pending = self.begin_transfer(descriptor.size)?;
        let buffer = super::scoped_create(
            &self.census,
            device,
            &self.owner,
            self.class,
            descriptor.size,
            || device.create_buffer(descriptor),
        )?;
        Ok(Tracked::new(buffer, pending.commit()))
    }

    /// Creates a texture from the reserved bytes, counting it once under the reservation's
    /// owner. Only bytes beyond the remaining reservation need fresh admission.
    ///
    /// # Errors
    /// [`MemoryRefusal`] when the texture needs more than is left of the reservation and the
    /// rest does not fit, or when the device rejects the allocation.
    pub fn create_texture(
        &self,
        device: &wgpu::Device,
        descriptor: &wgpu::TextureDescriptor<'_>,
    ) -> Result<Tracked<wgpu::Texture>, MemoryRefusal> {
        let bytes = texture_backing_bytes(descriptor);
        let pending = self.begin_transfer(bytes)?;
        let texture =
            super::scoped_create(&self.census, device, &self.owner, self.class, bytes, || {
                device.create_texture(descriptor)
            })?;
        Ok(Tracked::new(texture, pending.commit()))
    }

    /// Counts `bytes` of a resource created outside the census, such as by a crate without a
    /// census, from this reservation. The rest of the reservation is released.
    ///
    /// # Errors
    /// [`MemoryRefusal`] when `bytes` exceed the reservation and the rest does not fit.
    pub fn count(self, bytes: u64) -> Result<super::CensusEntry, MemoryRefusal> {
        let pending = self.begin_transfer(bytes)?;
        Ok(pending.commit())
    }

    /// Hold the entire request before calling the device. The guard borrows the reservation,
    /// so it cannot drop until this transfer has committed or rolled back.
    fn begin_transfer(&self, bytes: u64) -> Result<PendingTransfer<'_>, MemoryRefusal> {
        let mut reserved = self.census.reserved_bytes();
        let held = self.bytes();
        let covered = bytes.min(held);
        let excess = bytes - covered;
        self.census
            .admit_with_reserved(self.class, &self.owner, excess, *reserved)?;
        self.held.store(held - covered, Ordering::Relaxed);
        *reserved = reserved.saturating_add(u128::from(excess));
        Ok(PendingTransfer {
            reservation: self,
            covered,
            excess,
            active: true,
        })
    }
}

struct PendingTransfer<'a> {
    reservation: &'a Reservation,
    covered: u64,
    excess: u64,
    active: bool,
}

impl PendingTransfer<'_> {
    fn commit(mut self) -> super::CensusEntry {
        let census = &self.reservation.census;
        let mut reserved = census.reserved_bytes();
        let bytes = self.covered + self.excess;
        let entry = census.count_named(self.reservation.class, &self.reservation.owner, bytes);
        *reserved -= u128::from(bytes);
        self.active = false;
        entry
    }
}

impl Drop for PendingTransfer<'_> {
    fn drop(&mut self) {
        if !self.active {
            return;
        }
        let mut reserved = self.reservation.census.reserved_bytes();
        self.reservation
            .held
            .fetch_add(self.covered, Ordering::Relaxed);
        *reserved -= u128::from(self.excess);
    }
}

impl Drop for Reservation {
    fn drop(&mut self) {
        let held = self.held.swap(0, Ordering::Relaxed);
        let mut reserved = self.census.reserved_bytes();
        *reserved -= u128::from(held);
    }
}

#[cfg(test)]
mod transition_tests {
    use super::{MemoryCensus, ResourceClass};

    #[test]
    fn reservation_transfer_remains_charged_until_the_live_entry_exists() {
        let census = MemoryCensus::new();
        census.set_capacity(256);
        let reservation = census.reserve(ResourceClass::Mesh, "draw", 256).unwrap();

        let charge = reservation.begin_transfer(256).unwrap();

        let refused = census
            .reserve(ResourceClass::Texture, "concurrent draw", 1)
            .expect_err("bytes must remain held during the reservation-to-entry transition");
        assert_eq!(refused.owner, "concurrent draw");
        assert_eq!(refused.class, ResourceClass::Texture);
        assert_eq!(refused.bytes, 1);
        assert_eq!(refused.free, 0);
        assert!(refused.cause.is_none());

        let entry = charge.commit();
        assert_eq!(census.free(), Some(0));
        drop(entry);
        assert_eq!(census.free(), Some(256));
    }

    #[test]
    fn partially_covered_transfer_keeps_excess_charged_against_reservations() {
        let census = MemoryCensus::new();
        census.set_capacity(64);
        let reservation = census.reserve(ResourceClass::Mesh, "draw", 16).unwrap();

        let charge = reservation.begin_transfer(64).unwrap();
        let competing = census.reserve(ResourceClass::Texture, "other", 1);

        assert!(
            competing.is_err(),
            "the entire transfer must remain charged"
        );
        drop(charge);
        assert_eq!(census.free(), Some(48));
    }

    #[test]
    fn same_reservation_cannot_spend_pending_bytes_twice() {
        let census = MemoryCensus::new();
        census.set_capacity(64);
        let reservation = census.reserve(ResourceClass::Mesh, "draw", 64).unwrap();
        let pending = reservation.begin_transfer(48).unwrap();
        let refused = std::thread::scope(|scope| {
            scope
                .spawn(|| reservation.begin_transfer(32).err().unwrap())
                .join()
                .unwrap()
        });
        assert_eq!((refused.bytes, refused.free), (16, 0));
        assert_eq!(reservation.bytes(), 16);
        let remaining = reservation.begin_transfer(16).unwrap();
        assert_eq!(reservation.bytes(), 0);
        drop(pending);
        assert_eq!(reservation.bytes(), 48);
        assert_eq!(census.free(), Some(0));
        drop(remaining);
        assert_eq!(reservation.bytes(), 64);
        drop(reservation);
        assert_eq!(census.free(), Some(64));
    }

    #[test]
    fn pending_storage_is_charged_once_and_only_uncovered_bytes_are_admitted() {
        let census = MemoryCensus::new();
        census.set_capacity(80);
        let reservation = census.reserve(ResourceClass::Mesh, "draw", 16).unwrap();
        let refused = reservation.begin_transfer(81).err().unwrap();
        assert_eq!((refused.bytes, refused.free), (65, 64));
        assert_eq!(reservation.bytes(), 16);
        let pending = reservation.begin_transfer(64).unwrap();
        assert_eq!(census.free(), Some(16));
        assert_eq!(census.snapshot().total(), 0);
        let other = census.reserve(ResourceClass::Texture, "other", 16).unwrap();
        assert_eq!(census.free(), Some(0));
        drop(pending);
        assert_eq!(census.free(), Some(48));
        assert_eq!(reservation.bytes(), 16);
        drop(other);
        let live = reservation.count(64).unwrap();
        assert_eq!(census.free(), Some(16));
        assert_eq!(census.snapshot().total(), 64);
        drop(live);
        assert_eq!(census.free(), Some(80));
    }

    #[test]
    fn reservations_made_before_capacity_is_known_do_not_wrap() {
        let census = MemoryCensus::new();
        let first = census
            .reserve(ResourceClass::Mesh, "first", u64::MAX)
            .unwrap();
        let last = census.reserve(ResourceClass::Mesh, "last", 1).unwrap();
        census.set_capacity(32);
        assert_eq!(census.free(), Some(0));
        drop(first);
        assert_eq!(census.free(), Some(31));
        drop(last);
        assert_eq!(census.free(), Some(32));
    }
}
