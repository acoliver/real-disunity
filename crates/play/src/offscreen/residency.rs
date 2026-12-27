//! Frame lookups over caller-supplied availability or the adapter's resident assets.

use std::collections::{BTreeMap, BTreeSet};

use super::bounds::Bounds;
use super::frame::{Available, Skip};
use super::stand_ins::StandInReason;

/// A stored asset the adapter has read, with the last epoch that named it.
#[derive(Clone, Copy)]
pub(super) struct Stored {
    pub(super) generation: u64,
    /// Zero for meshes.
    pub(super) sampler_generation: u64,
    pub(super) usable: bool,
    /// A mesh with nothing to draw, which is not a failure.
    pub(super) empty: bool,
    pub(super) last_named: u64,
}

/// A mesh the adapter has read, with what mapping a draw of it needs. One lookup answers whether it
/// is usable, whether it is empty, the box of its vertices and the index count of each sub-mesh.
pub(super) struct ResidentMesh {
    pub(super) stored: Stored,
    /// The box of the vertices. Only a usable mesh has one.
    pub(super) bounds: Option<Bounds>,
    /// The index count of each sub-mesh. Only a usable mesh has any.
    pub(super) sub_meshes: Vec<u32>,
}

/// The most identities one kind of storage remembers having given back. Past it the identity given
/// back longest ago is forgotten, so a long run cannot grow the record without bound; a forgotten
/// identity that comes back is uploaded without being counted as uploaded again.
pub(super) const EVICTED_LIMIT: usize = 65_536;

/// The stored textures or meshes a reclaim gave back, by identity, with the bytes the budget
/// charged for each and the epoch of the reclaim. An identity leaves the record when it is
/// uploaded again.
#[derive(Default)]
pub(super) struct Evicted {
    given_back: BTreeMap<u64, (u64, u64)>,
}

impl Evicted {
    pub(super) fn note(&mut self, identity: u64, bytes: u64, epoch: u64) {
        if self.given_back.len() >= EVICTED_LIMIT
            && !self.given_back.contains_key(&identity)
            && let Some(oldest) = self
                .given_back
                .iter()
                .min_by_key(|(_, (_, at))| *at)
                .map(|(identity, _)| *identity)
        {
            self.given_back.remove(&oldest);
        }
        self.given_back.insert(identity, (bytes, epoch));
    }

    /// The bytes `identity` was given back with, if it was and has not been uploaded since.
    pub(super) fn take(&mut self, identity: u64) -> Option<u64> {
        self.given_back.remove(&identity).map(|(bytes, _)| bytes)
    }

    #[cfg(test)]
    pub(super) fn len(&self) -> usize {
        self.given_back.len()
    }
}

#[derive(Default)]
pub(super) struct Residency {
    pub(super) evicted_meshes: Evicted,
    pub(super) evicted_textures: Evicted,
    pub(super) meshes: BTreeMap<u64, ResidentMesh>,
    /// Changes to boxes returned by resident mesh lookups.
    pub(super) box_changes: u64,
    /// Empty and malformed generations have no draw data and expire on their first unnamed frame.
    unusable_meshes: BTreeSet<u64>,
    pub(super) textures: BTreeMap<u64, Stored>,
    pub(super) refused: BTreeMap<u64, StandInReason>,
}

impl Residency {
    /// Keeps a mesh the upload came to. The box and the sub-mesh counts of a mesh that is not
    /// usable are dropped, so a mesh with no draw data never offers stale data.
    pub(super) fn store_mesh(
        &mut self,
        identity: u64,
        stored: Stored,
        bounds: Option<Bounds>,
        sub_meshes: Vec<u32>,
    ) {
        let current = if stored.usable { bounds.as_ref() } else { None };
        let old = self
            .meshes
            .get(&identity)
            .and_then(|mesh| bounds_bits(mesh.bounds.as_ref()));
        let changed = old != bounds_bits(current);
        if changed {
            self.box_changes = self.box_changes.saturating_add(1);
        }
        let resident = if stored.usable {
            self.unusable_meshes.remove(&identity);
            ResidentMesh {
                stored,
                bounds,
                sub_meshes,
            }
        } else {
            self.unusable_meshes.insert(identity);
            ResidentMesh {
                stored,
                bounds: None,
                sub_meshes: Vec::new(),
            }
        };
        self.meshes.insert(identity, resident);
    }

    pub(super) fn forget_mesh(&mut self, identity: u64) {
        if self
            .meshes
            .remove(&identity)
            .is_some_and(|mesh| mesh.bounds.is_some())
        {
            self.box_changes = self.box_changes.saturating_add(1);
        }
        self.unusable_meshes.remove(&identity);
    }

    pub(super) fn expire_unnamed_meshes(
        &mut self,
        named: &BTreeSet<u64>,
        mut retire_id: impl FnMut(u64),
    ) {
        for identity in self
            .unusable_meshes
            .extract_if(.., |id| !named.contains(id))
        {
            if self
                .meshes
                .remove(&identity)
                .is_some_and(|mesh| mesh.bounds.is_some())
            {
                self.box_changes = self.box_changes.saturating_add(1);
            }
            retire_id(identity);
        }
    }
}

pub(super) fn bounds_bits(bounds: Option<&Bounds>) -> Option<[u32; 6]> {
    bounds.map(|bounds| {
        [
            bounds.min[0],
            bounds.min[1],
            bounds.min[2],
            bounds.max[0],
            bounds.max[1],
            bounds.max[2],
        ]
        .map(f32::to_bits)
    })
}

pub(super) struct FrameAssets<'a> {
    pub(super) available: &'a Available,
    pub(super) meshes: MeshLookup<'a>,
    pub(super) textures: TextureLookup<'a>,
}

impl<'a> From<&'a Available> for FrameAssets<'a> {
    fn from(available: &'a Available) -> Self {
        Self {
            available,
            meshes: MeshLookup::Supplied(available),
            textures: TextureLookup::Supplied {
                usable: &available.textures,
                refused: &available.refused_textures,
                revisions: Some(&available.texture_revisions),
            },
        }
    }
}

impl<'a> FrameAssets<'a> {
    pub(super) fn resident(
        available: &'a Available,
        assets: &'a Residency,
        wanted: &'a BTreeSet<u64>,
    ) -> Self {
        Self {
            available,
            meshes: MeshLookup::Resident(assets),
            textures: TextureLookup::Resident { assets, wanted },
        }
    }
}

#[cfg(test)]
thread_local! {
    static MESH_LOOKUPS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// Counts one lookup in a resident mesh map, so tests can hold a draw to one lookup.
fn counted() {
    #[cfg(test)]
    MESH_LOOKUPS.with(|count| count.set(count.get() + 1));
}

/// The resident mesh map lookups this thread made since the last call.
#[cfg(test)]
pub(super) fn take_mesh_lookups() -> usize {
    MESH_LOOKUPS.with(|count| count.replace(0))
}

pub(super) enum MeshLookup<'a> {
    Supplied(&'a Available),
    Resident(&'a Residency),
}

impl<'a> MeshLookup<'a> {
    fn resident(assets: &'a Residency, id: u64) -> Option<&'a ResidentMesh> {
        counted();
        assets.meshes.get(&id)
    }

    pub(super) fn is_usable(&self, id: u64) -> bool {
        match self {
            Self::Supplied(available) => available.meshes.contains(&id),
            Self::Resident(assets) => {
                Self::resident(assets, id).is_some_and(|held| held.stored.usable)
            }
        }
    }

    pub(super) fn bounds(&self, id: u64) -> Option<&'a Bounds> {
        match self {
            Self::Supplied(available) => available.bounds.get(&id),
            Self::Resident(assets) => Self::resident(assets, id)
                .filter(|held| held.stored.usable)
                .and_then(|held| held.bounds.as_ref()),
        }
    }

    pub(super) fn box_changes(&self) -> Option<u64> {
        match self {
            Self::Supplied(_) => None,
            Self::Resident(assets) => Some(assets.box_changes),
        }
    }

    pub(super) fn bounds_bits(&self, id: u64) -> Option<[u32; 6]> {
        match self {
            Self::Supplied(available) => bounds_bits(available.bounds.get(&id)),
            Self::Resident(assets) => {
                let bounds = Self::resident(assets, id)
                    .filter(|held| held.stored.usable)
                    .and_then(|held| held.bounds.as_ref());
                bounds_bits(bounds)
            }
        }
    }

    pub(super) fn submeshes_for_draw(&self, id: u64) -> Result<&'a [u32], Skip> {
        let (usable, empty, counts) = match self {
            Self::Supplied(available) => (
                available.meshes.contains(&id),
                available.empty_meshes.contains(&id),
                available.sub_meshes.get(&id).map_or(&[][..], Vec::as_slice),
            ),
            Self::Resident(assets) => {
                let held = Self::resident(assets, id).ok_or(Skip::MeshUnavailable)?;
                (
                    held.stored.usable,
                    held.stored.empty,
                    held.sub_meshes.as_slice(),
                )
            }
        };
        if empty {
            return Err(Skip::EmptyMesh);
        }
        if !usable {
            return Err(Skip::MeshUnavailable);
        }
        Ok(counts)
    }
}

#[derive(Clone, Copy)]
pub(super) enum TextureLookup<'a> {
    Supplied {
        usable: &'a BTreeSet<u64>,
        refused: &'a BTreeMap<u64, StandInReason>,
        revisions: Option<&'a BTreeMap<u64, (u64, u64)>>,
    },
    Resident {
        assets: &'a Residency,
        wanted: &'a BTreeSet<u64>,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(super) struct TextureStatus {
    pub(super) revisions: Option<(u64, u64)>,
    pub(super) usable: bool,
    pub(super) refusal: Option<StandInReason>,
}

impl TextureLookup<'_> {
    pub(super) fn is_usable(self, id: u64) -> bool {
        match self {
            Self::Supplied { usable, .. } => usable.contains(&id),
            Self::Resident { assets, .. } => {
                assets.textures.get(&id).is_some_and(|held| held.usable)
            }
        }
    }

    pub(super) fn refusal(self, id: u64) -> Option<StandInReason> {
        match self {
            Self::Supplied { refused, .. } => refused.get(&id).copied(),
            Self::Resident { assets, wanted } if wanted.contains(&id) => {
                assets.refused.get(&id).copied()
            }
            Self::Resident { .. } => None,
        }
    }

    pub(super) fn status(self, id: u64) -> TextureStatus {
        let (usable, revisions) = match self {
            Self::Supplied {
                usable, revisions, ..
            } => (
                usable.contains(&id),
                revisions.and_then(|revisions| revisions.get(&id).copied()),
            ),
            Self::Resident { assets, wanted } => {
                let held = assets.textures.get(&id);
                (
                    held.is_some_and(|held| held.usable),
                    held.filter(|_| wanted.contains(&id))
                        .map(|held| (held.generation, held.sampler_generation)),
                )
            }
        };
        TextureStatus {
            revisions,
            usable,
            refusal: self.refusal(id),
        }
    }
}
