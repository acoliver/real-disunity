//! Submitted page residency over persistent, game-declared target layers.
use super::{GameTargets, TargetBackingId};
use std::collections::{HashMap, HashSet};
use std::hash::Hash;
use worldrunner_render_gpu::submission::{Publications, TransactionStatus};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PageState {
    Missing,
    SourceSubmitted,
    Ready,
}

#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum PageArraysError {
    #[error("page slots are insufficient for the requested candidate")]
    InsufficientSlots,
    #[error("a previous page frame is still recording")]
    FrameRecording,
    #[error("page writes do not match the required target, layer, and mip set")]
    InvalidWrites,
    #[error("target is not declared")]
    UnknownTarget,
    #[error("target is not persistent")]
    NotPersistent,
    #[error("target is a borrowed route target")]
    RouteTarget,
    #[error("target has too few layers")]
    TooFewLayers,
    #[error("target has too few mips")]
    TooFewMips,
    #[error("source layers are full")]
    SourceLayersFull,
    #[error("page has no submitted source")]
    MissingSource,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct PageWrite {
    pub target: &'static str,
    pub layer: u32,
    pub mip: u32,
}

struct Pending<K> {
    owner: Publications,
    key: K,
    writes: Vec<PageWrite>,
}

/// Maintains one published page mapping and one stable candidate mapping.
pub struct PageArrays<K: Copy + Eq + Hash> {
    slots: u32,
    targets: Vec<&'static str>,
    published: Vec<(K, u32)>,
    states: HashMap<K, PageState>,
    candidate: Vec<(K, u32)>,
    pending: Vec<Pending<K>>,
    source_slots: u32,
    sources: HashMap<K, u32>,
    backing_ids: Option<Vec<TargetBackingId>>,
}

/// A frame plan's immutable production order and assigned output layers.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PagePlan<K> {
    production: Vec<(K, u32)>,
    selection: Vec<(K, u32)>,
}

impl<K: Copy + Eq + Hash> PagePlan<K> {
    pub fn production(&self) -> &[(K, u32)] {
        &self.production
    }

    pub fn selection(&self) -> &[(K, u32)] {
        &self.selection
    }
}

impl<K: Copy + Eq + Hash> PageArrays<K> {
    pub fn new(slots: u32, targets: impl IntoIterator<Item = &'static str>) -> Self {
        Self::with_source_layers(slots, targets, 0)
    }

    pub fn with_source_layers(
        slots: u32,
        targets: impl IntoIterator<Item = &'static str>,
        source_slots: u32,
    ) -> Self {
        Self {
            slots,
            targets: targets.into_iter().collect(),
            published: Vec::new(),
            states: HashMap::new(),
            candidate: Vec::new(),
            pending: Vec::new(),
            source_slots,
            sources: HashMap::new(),
            backing_ids: None,
        }
    }

    /// Resolve earlier frame batches and return the stable plan for this frame.
    pub fn begin(
        &mut self,
        current: &Publications,
        requested: impl IntoIterator<Item = K>,
        targets: &GameTargets,
    ) -> Result<PagePlan<K>, PageArraysError> {
        self.validate_targets(targets)?;
        self.refresh_backings(targets)?;
        self.resolve(current, targets)?;
        self.make_candidate(requested)
    }

    /// Create a candidate from the caller's requested order, or return the existing candidate.
    pub fn request_candidate(
        &mut self,
        requested: impl IntoIterator<Item = K>,
    ) -> Result<PagePlan<K>, PageArraysError> {
        self.make_candidate(requested)
    }

    /// Re-offer the current candidate without changing its assignments or production order.
    pub fn retry_candidate(&mut self) -> Result<PagePlan<K>, PageArraysError> {
        self.make_candidate(std::iter::empty())
    }

    fn make_candidate(
        &mut self,
        requested: impl IntoIterator<Item = K>,
    ) -> Result<PagePlan<K>, PageArraysError> {
        if !self.candidate.is_empty() {
            let production = self
                .candidate
                .iter()
                .filter(|(key, _)| self.states.get(key) != Some(&PageState::Ready))
                .copied()
                .collect();
            return Ok(PagePlan {
                production,
                selection: self.candidate.clone(),
            });
        }
        let mut selection = Vec::new();
        let mut production = Vec::new();
        let used: HashSet<_> = self.published.iter().map(|(_, slot)| *slot).collect();
        let mut free = (0..self.slots).filter(|slot| !used.contains(slot));
        let mut seen = HashSet::new();
        for key in requested {
            if !seen.insert(key) {
                continue;
            }
            if let Some((_, slot)) = self.published.iter().find(|(old, _)| *old == key) {
                selection.push((key, *slot));
            } else {
                let slot = free.next().ok_or(PageArraysError::InsufficientSlots)?;
                selection.push((key, slot));
                production.push((key, slot));
            }
        }
        for (key, _) in &selection {
            if !self.published.iter().any(|(published, _)| published == key)
                && self.states.get(key) != Some(&PageState::SourceSubmitted)
            {
                self.states.insert(*key, PageState::Missing);
            }
        }
        self.candidate.clone_from(&selection);
        Ok(PagePlan {
            production,
            selection,
        })
    }

    /// Validate and retain a page's exact writes and its transaction authority.
    pub fn record(
        &mut self,
        owner: Publications,
        key: K,
        writes: &[PageWrite],
        targets: &GameTargets,
    ) -> Result<(), PageArraysError> {
        let slot = self
            .candidate
            .iter()
            .find(|(candidate, _)| *candidate == key)
            .map(|(_, slot)| *slot)
            .ok_or(PageArraysError::InvalidWrites)?;
        let mut expected = Vec::new();
        for &name in &self.targets {
            let (layers, mips, persistent) = targets
                .page_target_shape(name)
                .ok_or(PageArraysError::UnknownTarget)?;
            if targets.is_route_target(name) {
                return Err(PageArraysError::RouteTarget);
            }
            if !persistent {
                return Err(PageArraysError::NotPersistent);
            }
            if layers <= slot {
                return Err(PageArraysError::TooFewLayers);
            }
            expected.extend((0..mips).map(|mip| PageWrite {
                target: name,
                layer: slot,
                mip,
            }));
        }
        let actual: HashSet<_> = writes.iter().copied().collect();
        if actual.len() != writes.len()
            || actual.len() != expected.len()
            || expected.iter().any(|write| !actual.contains(write))
        {
            return Err(PageArraysError::InvalidWrites);
        }
        self.pending.push(Pending {
            owner,
            key,
            writes: writes.to_vec(),
        });
        Ok(())
    }

    fn resolve(
        &mut self,
        current: &Publications,
        targets: &GameTargets,
    ) -> Result<(), PageArraysError> {
        let mut retained = Vec::new();
        let pending = std::mem::take(&mut self.pending);
        let mut batches = pending.into_iter();
        while let Some(batch) = batches.next() {
            if batch.owner.same_frame(current) {
                retained.push(batch);
                continue;
            }
            match batch.owner.status() {
                TransactionStatus::Preparing => {
                    self.pending = retained;
                    self.pending.push(batch);
                    self.pending.extend(batches);
                    return Err(PageArraysError::FrameRecording);
                }
                TransactionStatus::Cancelled => {}
                TransactionStatus::Submitted => {
                    if batch
                        .writes
                        .iter()
                        .all(|write| targets.is_mip_written(write.target, write.layer, write.mip))
                    {
                        self.states.insert(batch.key, PageState::Ready);
                    }
                }
            }
        }
        self.pending = retained;
        if !self.candidate.is_empty()
            && self
                .candidate
                .iter()
                .all(|(key, _)| self.states.get(key) == Some(&PageState::Ready))
        {
            self.published.clone_from(&self.candidate);
            self.candidate.clear();
        }
        Ok(())
    }

    fn refresh_backings(&mut self, targets: &GameTargets) -> Result<(), PageArraysError> {
        let ids = self
            .targets
            .iter()
            .map(|name| {
                targets
                    .target_backing_id(name)
                    .ok_or(PageArraysError::UnknownTarget)
            })
            .collect::<Result<Vec<_>, _>>()?;
        let unchanged = self.backing_ids.as_ref().is_some_and(|old| {
            old.len() == ids.len()
                && old
                    .iter()
                    .zip(&ids)
                    .all(|(left, right)| left.same_backing(right))
        });
        if !unchanged {
            self.published.clear();
            self.candidate.clear();
            self.pending.clear();
            self.states.clear();
            self.sources.clear();
            self.backing_ids = Some(ids);
        }
        Ok(())
    }

    fn validate_targets(&self, targets: &GameTargets) -> Result<(), PageArraysError> {
        for &name in &self.targets {
            let (layers, mips, persistent) = targets
                .page_target_shape(name)
                .ok_or(PageArraysError::UnknownTarget)?;
            if targets.is_route_target(name) {
                return Err(PageArraysError::RouteTarget);
            }
            if !persistent {
                return Err(PageArraysError::NotPersistent);
            }
            if layers < self.slots {
                return Err(PageArraysError::TooFewLayers);
            }
            if mips == 0 {
                return Err(PageArraysError::TooFewMips);
            }
        }
        Ok(())
    }

    pub fn published_slot(&self, key: K) -> Option<u32> {
        self.published
            .iter()
            .find(|(candidate, _)| *candidate == key)
            .map(|(_, slot)| *slot)
    }

    pub fn state(&self, key: K) -> Option<PageState> {
        self.states.get(&key).copied()
    }

    pub fn source_slot(&self, key: K) -> Result<Option<u32>, PageArraysError> {
        if let Some(slot) = self.sources.get(&key) {
            return Ok(Some(*slot));
        }
        let used: HashSet<_> = self.sources.values().copied().collect();
        let Some(slot) = (0..self.source_slots).find(|slot| !used.contains(slot)) else {
            return Ok(None);
        };
        Ok(Some(slot))
    }

    pub fn submit_source(&mut self, key: K) -> Result<u32, PageArraysError> {
        if let Some(slot) = self.sources.get(&key) {
            return Ok(*slot);
        }
        let used: HashSet<_> = self.sources.values().copied().collect();
        let slot = (0..self.source_slots)
            .find(|slot| !used.contains(slot))
            .ok_or(PageArraysError::SourceLayersFull)?;
        self.sources.insert(key, slot);
        self.states.insert(key, PageState::SourceSubmitted);
        Ok(slot)
    }

    pub fn finish_source(&mut self, key: K) -> Result<(), PageArraysError> {
        self.sources
            .remove(&key)
            .map(|_| ())
            .ok_or(PageArraysError::MissingSource)
    }
}
