//! The readings a packed block was built from, and the reuse check against later layers.
//!
//! A block is reusable while each member reads the value it read when it was packed. Layers
//! carry a content stamp, so a block that remembers the stamps of the layers it was last
//! checked against accepts the same layers again without reading any member.

use std::sync::{Arc, Mutex, PoisonError};

use crate::properties::{
    NameKey, PropertySet, PropertyValue, hash_name, lookup_keyed, same_reading,
};
use crate::unity::buffers::BufferLayout;

#[cfg(test)]
thread_local! {
    static READS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    static KEY_BUILDS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// Members read through [`MemberKeys::readings`] on this thread, for tests of what a check reads.
#[cfg(test)]
pub(super) fn member_reads() -> usize {
    READS.with(std::cell::Cell::get)
}

#[cfg(test)]
pub(super) fn member_key_builds() -> usize {
    KEY_BUILDS.with(std::cell::Cell::get)
}

/// The names of a buffer's members (including struct members), each hashed once. A member whose
/// name is an index has no name here and reads as missing.
pub(super) struct MemberKeys(Vec<Option<(Box<str>, u64)>>);

impl MemberKeys {
    pub(super) fn new(buffer: &BufferLayout) -> Self {
        #[cfg(test)]
        KEY_BUILDS.with(|builds| builds.set(builds.get() + 1));
        let members = buffer
            .members
            .iter()
            .chain(buffer.structs.iter().flat_map(|s| &s.members));
        Self(
            members
                .map(|member| {
                    let name = member.name.resolve(&[]).ok()?;
                    Some((Box::from(name), hash_name(name)))
                })
                .collect(),
        )
    }

    /// The first value of each member, before the packer's numeric coercions. A shadowed value
    /// cannot affect the packed bytes or missing member report.
    pub(super) fn readings<'a>(
        &'a self,
        layers: &'a [&PropertySet],
    ) -> impl Iterator<Item = Option<&'a PropertyValue>> {
        self.0.iter().map(|key| {
            #[cfg(test)]
            READS.with(|reads| reads.set(reads.get() + 1));
            let (name, hash) = key.as_ref()?;
            lookup_keyed(layers, NameKey::with_hash(name, *hash))
        })
    }
}

/// The member readings a block was packed from.
pub(super) struct Sources {
    keys: Arc<MemberKeys>,
    values: Vec<Option<PropertyValue>>,
    /// The stamp of each layer the readings were last found to hold for. A block is shared, and
    /// a check replaces the list as a whole, so no check sees a mix of two layer sets.
    stamps: Mutex<Vec<u64>>,
}

impl Sources {
    #[cfg(test)]
    pub(super) fn capture(buffer: &BufferLayout, layers: &[&PropertySet]) -> Self {
        Self::capture_keys(Arc::new(MemberKeys::new(buffer)), layers)
    }

    pub(super) fn capture_keys(keys: Arc<MemberKeys>, layers: &[&PropertySet]) -> Self {
        let values = keys
            .readings(layers)
            .map(Option::<&PropertyValue>::cloned)
            .collect();
        Self {
            keys,
            values,
            stamps: Mutex::new(stamps(layers)),
        }
    }

    pub(super) fn keys(&self) -> &MemberKeys {
        &self.keys
    }

    /// Whether every member still reads what it read when the block was packed.
    pub(super) fn matches(&self, layers: &[&PropertySet]) -> bool {
        if self.same_layers(layers) {
            return true;
        }
        let same = self
            .keys
            .readings(layers)
            .zip(&self.values)
            .all(|(current, retained)| same_reading(current, retained.as_ref()));
        if same {
            let mut held = self.stamps.lock().unwrap_or_else(PoisonError::into_inner);
            held.clear();
            held.extend(layers.iter().map(|set| set.stamp()));
        }
        same
    }

    /// The layers hold what they held at the last accepted check: the same number of them,
    /// each with the stamp of the same content.
    fn same_layers(&self, layers: &[&PropertySet]) -> bool {
        let held = self.stamps.lock().unwrap_or_else(PoisonError::into_inner);
        held.len() == layers.len()
            && held
                .iter()
                .zip(layers)
                .all(|(held, set)| *held == set.stamp())
    }
}

fn stamps(layers: &[&PropertySet]) -> Vec<u64> {
    layers.iter().map(|set| set.stamp()).collect()
}
