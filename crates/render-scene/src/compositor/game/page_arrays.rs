//! Submitted page residency over persistent, game-declared target layers.
use super::{GameTargets, TargetBackingId};
use std::collections::{HashMap, HashSet};
use std::hash::Hash;
use worldrunner_render_gpu::submission::{Publications, TransactionStatus};

/// How far the content of a page has come.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PageState {
    /// Nothing usable has been submitted.
    Missing,
    /// The page's source layer was submitted; the page itself was not.
    SourceSubmitted,
    /// Every mip of the page was submitted.
    Ready,
}

/// Why a frame could not be planned or its work not be recorded.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum PageArraysError {
    #[error("page slots are insufficient for the requested candidate")]
    InsufficientSlots,
    #[error("a previous page frame is still recording")]
    FrameRecording,
    #[error("page writes do not match the required target, layer, and mip set")]
    InvalidWrites,
    #[error("page work was not offered by this frame's plan")]
    WorkNotOffered,
    #[error("page work was already recorded in this frame")]
    WorkAlreadyRecorded,
    #[error("page recording belongs to another frame")]
    WrongFrame,
    #[error("requirement {0:?} is outside the declared requirement targets")]
    InvalidRequirement(PageWrite),
    #[error("target {0} is not declared")]
    UnknownTarget(&'static str),
    #[error("target {0} is not persistent")]
    NotPersistent(&'static str),
    #[error("target {0} is a borrowed route target")]
    RouteTarget(&'static str),
    #[error("target {0} has too few layers")]
    TooFewLayers(&'static str),
}

/// One mip of one layer of a declared target.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct PageWrite {
    pub target: &'static str,
    pub layer: u32,
    pub mip: u32,
}

/// The persistent targets that hold the pages. None of them may be a borrowed route target.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PageArraysDescription {
    /// Layers of every page target that may hold a page.
    pub page_slots: u32,
    /// Targets written for each page, all at the page's slot.
    pub page_targets: Vec<&'static str>,
    /// Layers of every source target. With 0, pages are written without a source step.
    pub source_layers: u32,
    /// Targets written for a page's source, all at the source's layer.
    pub source_targets: Vec<&'static str>,
    /// Targets a request may name in its requirements.
    pub requirement_targets: Vec<&'static str>,
}

/// The set of pages a caller wants published together.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PageRequest<K> {
    /// Pages in production order. Repeats are dropped.
    pub pages: Vec<K>,
    /// Other writes that must be submitted before the set is published.
    pub requirements: Vec<PageWrite>,
}

/// A piece of work a plan offers and [`PageArrays::record`] takes.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum PageWork<K> {
    Source(K),
    Page(K),
    Requirements,
}

/// What one frame may read and what it is asked to write.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PagePlan<K> {
    published: Vec<(K, u32)>,
    candidate: Vec<(K, u32)>,
    sources: Vec<(K, u32)>,
    pages: Vec<(K, u32, Option<u32>)>,
    requirements: Vec<PageWrite>,
    published_requirements: Vec<PageWrite>,
    published_id: Option<u64>,
    candidate_id: Option<u64>,
}

impl<K: Copy> PagePlan<K> {
    /// Pages that may be sampled, with their slots.
    pub fn published(&self) -> &[(K, u32)] {
        &self.published
    }
    /// Pages of the set in production, with their slots. Empty when nothing is in production.
    pub fn candidate(&self) -> &[(K, u32)] {
        &self.candidate
    }
    /// Sources to write in this frame, with their source layers.
    pub fn sources(&self) -> &[(K, u32)] {
        &self.sources
    }
    /// Pages to write in this frame: page, slot, and the source layer to read if there is one.
    pub fn pages(&self) -> &[(K, u32, Option<u32>)] {
        &self.pages
    }
    /// Requirements of the candidate that still have to be written.
    pub fn requirements(&self) -> &[PageWrite] {
        &self.requirements
    }
    /// Requirements the published set was submitted with.
    pub fn published_requirements(&self) -> &[PageWrite] {
        &self.published_requirements
    }
    /// Identity of the published set. It changes with every publication.
    pub fn published_id(&self) -> Option<u64> {
        self.published_id
    }
    /// The identity the candidate will have once it is published.
    pub fn candidate_id(&self) -> Option<u64> {
        self.candidate_id
    }
}

struct Batch<K> {
    owner: Publications,
    work: PageWork<K>,
    writes: Vec<PageWrite>,
}

/// One published set of pages, and at most one candidate set that replaces it as a whole when all
/// of its writes have been submitted.
pub struct PageArrays<K: Copy + Eq + Hash> {
    description: PageArraysDescription,
    published: Vec<(K, u32)>,
    candidate: Vec<(K, u32)>,
    published_id: Option<u64>,
    candidate_id: Option<u64>,
    states: HashMap<K, PageState>,
    pending: Vec<Batch<K>>,
    requirements: Vec<PageWrite>,
    published_requirements: Vec<PageWrite>,
    abandon: bool,
    last: Option<(Publications, PagePlan<K>)>,
    backings: Option<Vec<TargetBackingId>>,
    next_id: u64,
    source_layers: HashMap<K, u32>,
    requirement_done: bool,
}

impl<K: Copy + Eq + Hash> PageArrays<K> {
    pub fn new(description: PageArraysDescription) -> Self {
        Self {
            description,
            published: Vec::new(),
            candidate: Vec::new(),
            published_id: None,
            candidate_id: None,
            states: HashMap::new(),
            pending: Vec::new(),
            requirements: Vec::new(),
            published_requirements: Vec::new(),
            abandon: false,
            last: None,
            backings: None,
            next_id: 0,
            source_layers: HashMap::new(),
            requirement_done: false,
        }
    }

    /// Settles the work of finished frames and answers the plan of the frame `current` belongs to.
    ///
    /// The second call in a frame returns the same plan and ignores its request. A request is also
    /// ignored while a candidate exists. An empty request, or one for exactly the published pages,
    /// keeps the published set and its requirements, whatever requirements it names.
    pub fn begin(
        &mut self,
        current: &Publications,
        request: impl FnOnce(&PagePlan<K>) -> PageRequest<K>,
        targets: &GameTargets,
    ) -> Result<PagePlan<K>, PageArraysError> {
        if let Some((owner, plan)) = &self.last {
            if owner.same_frame(current) {
                return Ok(plan.clone());
            }
            if owner.status() == TransactionStatus::Preparing {
                return Err(PageArraysError::FrameRecording);
            }
        }
        if self
            .pending
            .iter()
            .any(|batch| batch.owner.status() == TransactionStatus::Preparing)
        {
            return Err(PageArraysError::FrameRecording);
        }
        self.validate(targets)?;
        self.refresh(targets)?;
        if self.abandon {
            self.drop_candidate();
            self.abandon = false;
        }
        self.resolve(targets);
        if self.candidate.is_empty() {
            let settled = self.make_plan();
            self.take_request(request(&settled), targets)?;
        }
        let plan = self.make_plan();
        self.last = Some((current.clone(), plan.clone()));
        Ok(plan)
    }

    /// Takes note of `work` that `owner`'s frame records. `writes` must name every mip the work
    /// covers exactly once. The work counts when the frame is submitted; otherwise it is offered
    /// again.
    pub fn record(
        &mut self,
        owner: Publications,
        work: PageWork<K>,
        writes: &[PageWrite],
        targets: &GameTargets,
    ) -> Result<(), PageArraysError> {
        let Some((frame, plan)) = &self.last else {
            return Err(PageArraysError::WorkNotOffered);
        };
        if !frame.same_frame(&owner) || owner.status() != TransactionStatus::Preparing {
            return Err(PageArraysError::WrongFrame);
        }
        if self
            .pending
            .iter()
            .any(|batch| batch.owner.same_frame(&owner) && batch.work == work)
        {
            return Err(PageArraysError::WorkAlreadyRecorded);
        }
        let expected = self.expected(work, plan, targets)?;
        if !same_writes(writes, &expected) {
            return Err(PageArraysError::InvalidWrites);
        }
        self.pending.push(Batch {
            owner,
            work,
            writes: writes.to_vec(),
        });
        Ok(())
    }

    /// Drops the candidate when the next frame begins, so that frame can take a new request. The
    /// current frame's plan stays valid.
    pub fn abandon_candidate(&mut self) {
        self.abandon = true;
    }

    /// How far `key` has come, or `None` for a page in neither set.
    pub fn state(&self, key: K) -> Option<PageState> {
        self.states.get(&key).copied()
    }

    /// The slot of `key` in the published set.
    pub fn published_slot(&self, key: K) -> Option<u32> {
        self.published
            .iter()
            .find(|(page, _)| *page == key)
            .map(|(_, slot)| *slot)
    }

    fn validate(&self, targets: &GameTargets) -> Result<(), PageArraysError> {
        for (names, needed) in [
            (&self.description.page_targets, self.description.page_slots),
            (
                &self.description.source_targets,
                self.description.source_layers,
            ),
            (&self.description.requirement_targets, 1),
        ] {
            for &name in names {
                if targets.is_route_target(name) {
                    return Err(PageArraysError::RouteTarget(name));
                }
                let Some((layers, _, persistent)) = targets.page_target_shape(name) else {
                    return Err(PageArraysError::UnknownTarget(name));
                };
                if !persistent {
                    return Err(PageArraysError::NotPersistent(name));
                }
                if layers < needed {
                    return Err(PageArraysError::TooFewLayers(name));
                }
            }
        }
        Ok(())
    }

    fn refresh(&mut self, targets: &GameTargets) -> Result<(), PageArraysError> {
        let names: Vec<_> = self
            .description
            .page_targets
            .iter()
            .chain(&self.description.source_targets)
            .chain(&self.description.requirement_targets)
            .copied()
            .collect();
        let ids = names
            .iter()
            .map(|&name| {
                targets
                    .target_backing_id(name)
                    .ok_or(PageArraysError::UnknownTarget(name))
            })
            .collect::<Result<Vec<_>, _>>()?;
        let same = self.backings.as_ref().is_some_and(|old| {
            old.len() == ids.len() && old.iter().zip(&ids).all(|(a, b)| a.same_backing(b))
        });
        if !same {
            self.published.clear();
            self.candidate.clear();
            self.pending.clear();
            self.states.clear();
            self.source_layers.clear();
            self.published_id = None;
            self.candidate_id = None;
            self.published_requirements.clear();
            self.requirements.clear();
            self.requirement_done = false;
            self.backings = Some(ids);
        }
        Ok(())
    }

    fn take_request(
        &mut self,
        request: PageRequest<K>,
        targets: &GameTargets,
    ) -> Result<(), PageArraysError> {
        if !self.candidate.is_empty() {
            return Ok(());
        }
        let mut seen = HashSet::new();
        let keys: Vec<_> = request
            .pages
            .into_iter()
            .filter(|key| seen.insert(*key))
            .collect();
        if keys.is_empty() || same_keys(&keys, &self.published) {
            return Ok(());
        }
        for write in &request.requirements {
            let valid_target = self.description.requirement_targets.contains(&write.target);
            let valid_subresource = targets
                .page_target_shape(write.target)
                .is_some_and(|(layers, mips, _)| write.layer < layers && write.mip < mips);
            if !valid_target || !valid_subresource {
                return Err(PageArraysError::InvalidRequirement(*write));
            }
        }
        let mut mapping = Vec::new();
        let used: HashSet<_> = self.published.iter().map(|(_, slot)| *slot).collect();
        let mut free = (0..self.description.page_slots).filter(|slot| !used.contains(slot));
        for key in keys {
            if let Some((_, slot)) = self.published.iter().find(|(old, _)| *old == key) {
                mapping.push((key, *slot));
            } else {
                mapping.push((key, free.next().ok_or(PageArraysError::InsufficientSlots)?));
            }
        }
        self.candidate = mapping;
        let mut listed = HashSet::new();
        self.requirements = request.requirements;
        self.requirements.retain(|write| listed.insert(*write));
        self.requirement_done = self.requirements.is_empty();
        self.next_id += 1;
        self.candidate_id = Some(self.next_id);
        for (key, _) in &self.candidate {
            if !self.published.iter().any(|(old, _)| old == key) {
                self.states.insert(*key, PageState::Missing);
            }
        }
        Ok(())
    }

    fn make_plan(&mut self) -> PagePlan<K> {
        let mut sources = Vec::new();
        let mut pages = Vec::new();
        for &(key, slot) in &self.candidate {
            let state = self.states.get(&key).copied().unwrap_or(PageState::Missing);
            if state == PageState::Ready || self.published.iter().any(|(old, _)| *old == key) {
                continue;
            }
            let source = if let Some(layer) = self.source_layers.get(&key).copied() {
                Some(layer)
            } else if self.description.source_layers == 0 {
                None
            } else {
                let used: HashSet<_> = self.source_layers.values().copied().collect();
                let layer = (0..self.description.source_layers).find(|layer| !used.contains(layer));
                if let Some(layer) = layer {
                    self.source_layers.insert(key, layer);
                }
                layer
            };
            if state == PageState::Missing
                && let Some(layer) = source
            {
                sources.push((key, layer));
            }
            if self.description.source_layers == 0 || state == PageState::SourceSubmitted {
                pages.push((key, slot, source));
            }
        }
        PagePlan {
            published: self.published.clone(),
            candidate: self.candidate.clone(),
            sources,
            pages,
            requirements: if self.requirement_done {
                Vec::new()
            } else {
                self.requirements.clone()
            },
            published_requirements: self.published_requirements.clone(),
            published_id: self.published_id,
            candidate_id: self.candidate_id,
        }
    }

    fn expected(
        &self,
        work: PageWork<K>,
        plan: &PagePlan<K>,
        targets: &GameTargets,
    ) -> Result<Vec<PageWrite>, PageArraysError> {
        if work == PageWork::Requirements {
            if plan.requirements.is_empty() {
                return Err(PageArraysError::WorkNotOffered);
            }
            return Ok(plan.requirements.clone());
        }
        let (layer, names) = match work {
            PageWork::Source(key) => (
                plan.sources
                    .iter()
                    .find(|(candidate, _)| *candidate == key)
                    .map(|(_, layer)| *layer)
                    .ok_or(PageArraysError::WorkNotOffered)?,
                &self.description.source_targets,
            ),
            PageWork::Page(key) => (
                plan.pages
                    .iter()
                    .find(|(candidate, _, _)| *candidate == key)
                    .map(|(_, slot, _)| *slot)
                    .ok_or(PageArraysError::WorkNotOffered)?,
                &self.description.page_targets,
            ),
            PageWork::Requirements => return Err(PageArraysError::WorkNotOffered),
        };
        let mut result = Vec::new();
        for &name in names {
            let (_, mips, _) = targets
                .page_target_shape(name)
                .ok_or(PageArraysError::UnknownTarget(name))?;
            result.extend((0..mips).map(|mip| PageWrite {
                target: name,
                layer,
                mip,
            }));
        }
        Ok(result)
    }

    fn resolve(&mut self, targets: &GameTargets) {
        let mut keep = Vec::new();
        for batch in std::mem::take(&mut self.pending) {
            match batch.owner.status() {
                TransactionStatus::Preparing => keep.push(batch),
                TransactionStatus::Cancelled => self.cancel(batch.work),
                TransactionStatus::Submitted => {
                    if batch
                        .writes
                        .iter()
                        .all(|w| targets.is_mip_written(w.target, w.layer, w.mip))
                    {
                        self.complete(batch.work);
                    } else {
                        self.cancel(batch.work);
                    }
                }
            }
        }
        self.pending = keep;
        let ready = !self.candidate.is_empty()
            && self.candidate.iter().all(|(key, _)| {
                self.published.iter().any(|(old, _)| old == key)
                    || self.states.get(key) == Some(&PageState::Ready)
            });
        if ready && self.requirement_done {
            self.publish_candidate();
        }
    }

    fn publish_candidate(&mut self) {
        self.published.clone_from(&self.candidate);
        self.published_id = self.candidate_id;
        self.published_requirements.clone_from(&self.requirements);
        self.candidate.clear();
        self.candidate_id = None;
        self.states
            .retain(|key, _| self.published.iter().any(|(old, _)| old == key));
        self.source_layers.clear();
        self.requirements.clear();
        self.requirement_done = false;
    }

    fn complete(&mut self, work: PageWork<K>) {
        match work {
            PageWork::Source(key) => {
                self.states.insert(key, PageState::SourceSubmitted);
            }
            PageWork::Page(key) => {
                self.states.insert(key, PageState::Ready);
                self.source_layers.remove(&key);
            }
            PageWork::Requirements => self.requirement_done = true,
        }
    }

    fn cancel(&mut self, work: PageWork<K>) {
        match work {
            PageWork::Source(key) => {
                self.states.insert(key, PageState::Missing);
                self.source_layers.remove(&key);
            }
            PageWork::Page(key) => {
                if self.description.source_layers == 0 {
                    self.states.insert(key, PageState::Missing);
                } else {
                    self.states.insert(key, PageState::SourceSubmitted);
                }
            }
            PageWork::Requirements => self.requirement_done = false,
        }
    }

    fn drop_candidate(&mut self) {
        let keys: HashSet<_> = self.candidate.iter().map(|(key, _)| *key).collect();
        self.pending.retain(|batch| match batch.work {
            PageWork::Page(key) | PageWork::Source(key) => !keys.contains(&key),
            PageWork::Requirements => false,
        });
        for key in keys {
            if !self.published.iter().any(|(old, _)| *old == key) {
                self.states.remove(&key);
            }
            self.source_layers.remove(&key);
        }
        self.candidate.clear();
        self.candidate_id = None;
        self.requirements.clear();
        self.requirement_done = false;
    }
}

fn same_writes(left: &[PageWrite], right: &[PageWrite]) -> bool {
    let a: HashSet<_> = left.iter().copied().collect();
    let b: HashSet<_> = right.iter().copied().collect();
    a.len() == left.len() && b.len() == right.len() && a == b
}

fn same_keys<K: Copy + Eq>(keys: &[K], published: &[(K, u32)]) -> bool {
    keys.len() == published.len()
        && keys
            .iter()
            .all(|key| published.iter().any(|(old, _)| old == key))
}
