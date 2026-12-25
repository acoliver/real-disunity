//! Admission before creation: the census holds the device's capacity, the bytes reserved for
//! planned resources and the bytes of live ones, and refuses by owner what does not fit.
use super::{MemoryCensus, ResourceClass, Tracked, texture_backing_bytes};
use std::sync::Arc;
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

    /// The bytes allocations may use: the stated capacity, or device-local memory less
    /// [`HEADROOM_BYTES`]. `None` while neither is known.
    pub fn capacity(&self) -> Option<u64> {
        let stated = self.stated.load(Ordering::Relaxed);
        if stated > 0 {
            return Some(stated);
        }
        self.device_local()
            .map(|bytes| bytes.saturating_sub(HEADROOM_BYTES))
    }

    /// Capacity not held by live or reserved resources; `None` while the capacity is unknown.
    pub fn free(&self) -> Option<u64> {
        let held = self.snapshot().total() + u128::from(self.reserved.load(Ordering::Relaxed));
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
        match self.free() {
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

    /// Holds `bytes` of `class` for `owner` before the resources exist.
    ///
    /// # Errors
    /// [`MemoryRefusal`] when they do not fit beside what is live and reserved.
    pub fn reserve(
        &self,
        class: ResourceClass,
        owner: &str,
        bytes: u64,
    ) -> Result<Reservation, MemoryRefusal> {
        self.admit_bytes(class, owner, bytes)?;
        self.reserved.fetch_add(bytes, Ordering::Relaxed);
        Ok(Reservation {
            census: self.clone(),
            class,
            owner: owner.to_owned(),
            held: Arc::new(AtomicU64::new(bytes)),
        })
    }
}

/// Bytes held for an owner's planned resources until they are created or the reservation drops.
/// A resource created under it moves its bytes from the reservation to the census.
#[derive(Debug)]
pub struct Reservation {
    census: MemoryCensus,
    class: ResourceClass,
    owner: String,
    held: Arc<AtomicU64>,
}

impl Reservation {
    pub fn owner(&self) -> &str {
        &self.owner
    }

    /// Bytes still reserved.
    pub fn bytes(&self) -> u64 {
        self.held.load(Ordering::Relaxed)
    }

    /// Creates a buffer from the reserved bytes, counting it once under the reservation's
    /// owner. The census does not admit again: the reservation already did.
    ///
    /// # Errors
    /// [`MemoryRefusal`] when the buffer needs more than is left of the reservation and the
    /// rest does not fit, or when the device rejects the allocation.
    pub fn create_buffer(
        &self,
        device: &wgpu::Device,
        descriptor: &wgpu::BufferDescriptor<'_>,
    ) -> Result<Tracked<wgpu::Buffer>, MemoryRefusal> {
        self.release_for(descriptor.size)?;
        self.census
            .create_buffer_reserved(device, &self.owner, self.class, descriptor)
    }

    /// Creates a texture from the reserved bytes, counting it once under the reservation's
    /// owner. The census does not admit again: the reservation already did.
    ///
    /// # Errors
    /// [`MemoryRefusal`] when the texture needs more than is left of the reservation and the
    /// rest does not fit.
    pub fn create_texture(
        &self,
        device: &wgpu::Device,
        descriptor: &wgpu::TextureDescriptor<'_>,
    ) -> Result<Tracked<wgpu::Texture>, MemoryRefusal> {
        self.release_for(texture_backing_bytes(descriptor))?;
        self.census
            .create_texture_reserved(device, &self.owner, self.class, descriptor)
    }

    /// Counts `bytes` of a resource created outside the census, such as by a crate without a
    /// census, from this reservation. The rest of the reservation is released.
    ///
    /// # Errors
    /// [`MemoryRefusal`] when `bytes` exceed the reservation and the rest does not fit.
    pub fn count(self, bytes: u64) -> Result<super::CensusEntry, MemoryRefusal> {
        self.release_for(bytes)?;
        Ok(self.census.count_named(self.class, &self.owner, bytes))
    }

    /// Moves `bytes` out of the reservation for a resource about to be counted; what exceeds
    /// the reservation is admitted on its own.
    fn release_for(&self, bytes: u64) -> Result<(), MemoryRefusal> {
        let held = self.bytes();
        let covered = bytes.min(held);
        self.census
            .admit_bytes(self.class, &self.owner, bytes - covered)?;
        self.held.fetch_sub(covered, Ordering::Relaxed);
        self.census.reserved.fetch_sub(covered, Ordering::Relaxed);
        Ok(())
    }
}

impl Drop for Reservation {
    fn drop(&mut self) {
        let held = self.held.swap(0, Ordering::Relaxed);
        self.census.reserved.fetch_sub(held, Ordering::Relaxed);
    }
}
