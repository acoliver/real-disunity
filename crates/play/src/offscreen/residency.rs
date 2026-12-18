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
    pub(super) meshes: BTreeMap<u64, Stored>,
    /// Empty and malformed generations have no draw data and expire on their first unnamed frame.
    unusable_meshes: BTreeSet<u64>,
    pub(super) bounds: BTreeMap<u64, Bounds>,
    pub(super) sub_meshes: BTreeMap<u64, Vec<u32>>,
    pub(super) textures: BTreeMap<u64, Stored>,
    pub(super) refused: BTreeMap<u64, StandInReason>,
}

impl Residency {
    pub(super) fn store_mesh(&mut self, identity: u64, stored: Stored) {
        if stored.usable {
            self.unusable_meshes.remove(&identity);
        } else {
            self.clear_mesh_draw_data(identity);
            self.unusable_meshes.insert(identity);
        }
        self.meshes.insert(identity, stored);
    }

    pub(super) fn forget_mesh(&mut self, identity: u64) {
        self.meshes.remove(&identity);
        self.unusable_meshes.remove(&identity);
        self.clear_mesh_draw_data(identity);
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
            self.meshes.remove(&identity);
            retire_id(identity);
        }
    }

    fn clear_mesh_draw_data(&mut self, identity: u64) {
        self.bounds.remove(&identity);
        self.sub_meshes.remove(&identity);
    }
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

pub(super) enum MeshLookup<'a> {
    Supplied(&'a Available),
    Resident(&'a Residency),
}

impl<'a> MeshLookup<'a> {
    pub(super) fn is_usable(&self, id: u64) -> bool {
        match self {
            Self::Supplied(available) => available.meshes.contains(&id),
            Self::Resident(assets) => assets.meshes.get(&id).is_some_and(|held| held.usable),
        }
    }

    pub(super) fn bounds(&self, id: u64) -> Option<&'a Bounds> {
        match self {
            Self::Supplied(available) => available.bounds.get(&id),
            Self::Resident(assets) if self.is_usable(id) => assets.bounds.get(&id),
            Self::Resident(_) => None,
        }
    }

    pub(super) fn submeshes_for_draw(&self, id: u64) -> Result<&'a [u32], Skip> {
        let (usable, empty, counts) = match self {
            Self::Supplied(available) => (
                available.meshes.contains(&id),
                available.empty_meshes.contains(&id),
                &available.sub_meshes,
            ),
            Self::Resident(assets) => {
                let held = assets.meshes.get(&id).ok_or(Skip::MeshUnavailable)?;
                (held.usable, held.empty, &assets.sub_meshes)
            }
        };
        if empty {
            return Err(Skip::EmptyMesh);
        }
        if !usable {
            return Err(Skip::MeshUnavailable);
        }
        Ok(counts.get(&id).map_or(&[], Vec::as_slice))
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

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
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
