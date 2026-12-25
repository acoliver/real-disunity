//! The memo [`GameTargets::plan_pass`](super::GameTargets::plan_pass) keeps: a game's pass
//! specs, source attachments and targets rarely change between frames, so the plan a pass
//! computes once can be reused while its inputs are unchanged and it remains cached.
//!
//! One memo belongs to one renderer generation's target store, shared by every clone of its
//! [`GameTargets`](super::GameTargets), so the ordinary and the depth-prefix feature of one
//! generation share it. Each cached occurrence retains only its latest successful plan. A moving
//! camera can change the sampled layers every frame without adding occurrences. A hit requires
//! equality of the entire key, and places the same outputs as a fresh plan:
//! views of the targets it attaches and samples into the frame's binding table, then the pass
//! declaration into the list, returning the feature pass. The frame's ordering, load
//! reconciliation and validation then run over them exactly as they do over a fresh plan.
//!
//! # The key, input by input
//!
//! `plan_pass` reads exactly these, and nothing else:
//!
//! - The spec: every field of the [`GamePassSpec`](super::GamePassSpec), which names the place,
//!   the occurrence, the colour outputs, the depth access, the layer, mip, frame and snapshot
//!   reads.
//! - The source pass and its attachments. Both the fitted prefix and full frame use the same
//!   source. Other passes affect ordering and load reconciliation after placement, not the walk.
//!   Selecting the source first checks that the feature owns this pass even on a memo hit.
//! - The targets: each backing of the generation's store, in order, by its declaration (name,
//!   format, layers, mips, lifetime, usage) and the extent it resolved to, which follows a frame
//!   resize, and the written state the frame's queries answer with: the frame's start flags of
//!   each persistent backing. The extent decides a view's size and a kept target's load, and
//!   the flags decide a retained load; both change only with the store or a recorded frame,
//!   never because a frame in preparation attached or read a target.
//! - The snapshots the feature declared on the [`GameTargets`](super::GameTargets) it plans
//!   with: `plan_pass` refuses a pass that reads more than they cover.
//!
//! The view table the plan appends to is not an input: it holds only what earlier plans of the
//! same frame added, and [`PlanningViews::extend_checked`] identity-checks the texture of a
//! resource that is already in the table. It is an output: the views a plan adds are part of
//! what the memo records, because they are the frame's only record of a target's kept contents.
//! A pass that samples a target a submitted frame wrote, in a frame where no pass writes it, has
//! no other producer. The views follow from the store (one memo per store) and the written state
//! (in the key), so the recorded ones are the ones the walk would make.
use super::plan::PlannedPass;
use super::snapshots::SnapshotReads;
use super::targets::{Backing, GameTargets};
use super::{GamePassSpec, TargetLifetime};
use std::borrow::Cow;
use std::collections::BTreeMap;
use std::sync::atomic::AtomicU64;
use std::sync::atomic::Ordering;
use worldrunner_render_post::{
    AttachmentDeclaration, AttachmentLoad, FeaturePass, FrameError, PassDeclaration, PassEntry,
    PassSlot, PlanningViews, ResourceRef,
};

/// The written state the frame's queries answer with, in store order: each persistent backing's
/// position and its start flags. Outside a frame these are the published flags.
type WrittenState = Vec<(usize, Vec<bool>)>;

/// One memo key: everything `plan_pass` reads.
#[derive(PartialEq, Eq)]
struct Key {
    source: PassShape,
    /// The declared targets of the generation, in store order.
    targets: Vec<TargetShape>,
    /// The persistent backings' written state, in store order.
    written: WrittenState,
    snapshots: SnapshotReads,
    spec: GamePassSpec,
}

/// The source pass of the place as the key holds it: the slot and occurrence the planning walk
/// finds by, and the colour and depth attachment declarations a plan copies into its own.
#[derive(Clone, PartialEq, Eq)]
struct PassShape {
    slot: PassSlot,
    occurrence: u32,
    color: Option<AttachmentShape>,
    additional_colors: Vec<AttachmentShape>,
    depth: Option<AttachmentShape>,
}

/// One attachment declaration as the key holds it.
#[derive(Clone, PartialEq, Eq)]
struct AttachmentShape {
    resource: ResourceRef,
    format: wgpu::TextureFormat,
    size: [u32; 2],
    samples: u32,
    load: LoadShape,
    store: wgpu::StoreOp,
    read_only: bool,
}

/// Preserve every channel bit when comparing clears, including signed zero.
#[derive(Clone, Copy, PartialEq, Eq)]
enum LoadShape {
    Load,
    ClearColor([u64; 4]),
    ClearDepth(u32),
}

/// One declared target's backing as the key holds it.
#[derive(Clone, PartialEq, Eq)]
pub(crate) struct TargetShape {
    name: &'static str,
    format: wgpu::TextureFormat,
    extent: [u32; 2],
    layers: u32,
    mips: u32,
    lifetime: TargetLifetime,
    usage: u32,
}

/// A cache budget, not a limit on the number or range of passes a game can submit.
const MAX_RETAINED_PLANS: usize = 1024;

struct SavedPlan {
    key: Key,
    plan: PlannedPass,
    reused: bool,
}

/// One queue entry per ID, even when a moving camera changes its sampled layers every frame.
/// Hits set a bit rather than moving entries. On eviction give each reused pass a second turn.
#[derive(Default)]
struct Plans {
    by_entry: BTreeMap<PassEntry, SavedPlan>,
    order: std::collections::VecDeque<PassEntry>,
}

impl Plans {
    fn lookup(&mut self, key: &Key) -> Option<PlannedPass> {
        let saved = self.by_entry.get_mut(&key.spec.entry())?;
        if saved.key != *key {
            return None;
        }
        saved.reused = true;
        Some(saved.plan.clone())
    }

    fn insert(&mut self, key: Key, plan: PlannedPass) -> Option<SavedPlan> {
        let id = key.spec.entry();
        let mut saved = SavedPlan {
            key,
            plan,
            reused: false,
        };
        if let Some(current) = self.by_entry.get_mut(&id) {
            saved.reused = true;
            return Some(std::mem::replace(current, saved));
        }
        let retired = (self.order.len() == MAX_RETAINED_PLANS).then(|| self.retire());
        self.order.push_back(id);
        self.by_entry.insert(id, saved);
        retired
    }

    fn retire(&mut self) -> SavedPlan {
        loop {
            let id = self.order.pop_front().expect("full plan cache");
            let saved = self.by_entry.get_mut(&id).expect("queued plan");
            if !std::mem::take(&mut saved.reused) {
                return self.by_entry.remove(&id).expect("queued plan");
            }
            self.order.push_back(id);
        }
    }
}

/// The memo of one renderer generation, shared by all views of its target store. The planning
/// walk holds no lock.
#[derive(Default)]
pub(super) struct PlanMemo {
    entries: std::sync::Mutex<Plans>,
    /// The plans the memo computed, which the tests count.
    computations: AtomicU64,
}

impl PlanMemo {
    #[cfg(test)]
    pub(super) fn retained_plans(&self) -> usize {
        let entries = self.entries.lock().unwrap();
        assert_eq!(entries.order.len(), entries.by_entry.len());
        entries.by_entry.len()
    }

    #[cfg(test)]
    pub(super) fn computations(&self) -> u64 {
        self.computations.load(Ordering::Relaxed)
    }

    /// Records the plan of `key`, counting the computation.
    fn insert(&self, key: Key, entry: PlannedPass) {
        self.computations.fetch_add(1, Ordering::Relaxed);
        // Drop the superseded plan and its attachment views outside the lock.
        let previous = self
            .entries
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .insert(key, entry);
        drop(previous);
    }
}

impl Key {
    fn of(targets: &GameTargets, source: &PassDeclaration, spec: &GamePassSpec) -> Self {
        Self {
            source: PassShape::of(source),
            targets: targets.store().backing_shapes(),
            written: targets.written_state(),
            snapshots: targets.snapshot_reads(),
            spec: spec.clone(),
        }
    }
}

impl PassShape {
    fn of(pass: &PassDeclaration) -> Self {
        Self {
            slot: pass.slot,
            occurrence: pass.occurrence,
            color: pass.color.as_ref().map(AttachmentShape::of),
            additional_colors: pass
                .additional_colors
                .iter()
                .map(AttachmentShape::of)
                .collect(),
            depth: pass.depth.as_ref().map(AttachmentShape::of),
        }
    }
}

impl AttachmentShape {
    fn of(attachment: &AttachmentDeclaration) -> Self {
        let load = match &attachment.load {
            AttachmentLoad::Load => LoadShape::Load,
            AttachmentLoad::ClearColor(color) => {
                LoadShape::ClearColor([color.r, color.g, color.b, color.a].map(f64::to_bits))
            }
            AttachmentLoad::ClearDepth(depth) => LoadShape::ClearDepth(depth.to_bits()),
        };
        Self {
            resource: attachment.resource,
            format: attachment.format,
            size: attachment.size,
            samples: attachment.samples,
            load,
            store: attachment.store,
            read_only: attachment.read_only,
        }
    }
}

impl TargetShape {
    pub(super) fn of(backing: &Backing) -> Self {
        let (declaration, extent) = backing.shape();
        Self {
            name: declaration.name,
            format: declaration.format,
            extent,
            layers: declaration.layers,
            mips: declaration.mips,
            lifetime: declaration.lifetime,
            usage: declaration.usage.bits(),
        }
    }

    /// A route target the store borrows: one layer and one mip, no lifetime or usage of its
    /// own, at the extent the route last planned. A resize changes the extent and replans.
    pub(super) fn route(name: &'static str, format: wgpu::TextureFormat, extent: [u32; 2]) -> Self {
        Self {
            name,
            format,
            extent,
            layers: 1,
            mips: 1,
            lifetime: TargetLifetime::PerFrame,
            usage: 0,
        }
    }
}

/// Returns the declaration used to plan a game pass, including the lit frame colour for a
/// `BeforeOpaque` frame writer when deferred lighting is present.
pub(super) fn source_for_plan<'a>(
    targets: &GameTargets,
    spec: &GamePassSpec,
    passes: &'a [PassDeclaration],
) -> Result<Cow<'a, PassDeclaration>, FrameError> {
    let source = targets.source_pass(spec, passes)?;
    if spec.place != worldrunner_render_post::GamePlace::BeforeOpaque {
        return Ok(Cow::Borrowed(source));
    }
    let Some(lighting_color) = passes
        .iter()
        .find(|pass| pass.slot == PassSlot::DeferredLighting)
        .and_then(|pass| pass.color.as_ref())
    else {
        return Ok(Cow::Borrowed(source));
    };
    let mut adjusted = source.clone();
    adjusted.color = Some(lighting_color.clone());
    Ok(Cow::Owned(adjusted))
}

/// Plans one pass through the memo: the memoized plan when the key matches, and the planning
/// walk, which records what it computed, otherwise. Either plan is then placed the same way. A
/// refusal of the walk is never recorded; a refusal to place (a view the frame's table already
/// names with another texture) depends on the table, not the key, so it is checked on every
/// placement and leaves the recorded plan as it is.
pub(super) fn plan_pass(
    targets: &GameTargets,
    spec: &GamePassSpec,
    passes: &mut Vec<PassDeclaration>,
    views: &mut PlanningViews<'_>,
) -> Result<FeaturePass, FrameError> {
    let frame_source = source_for_plan(targets, spec, passes)?;
    let key = Key::of(targets, &frame_source, spec);
    let memo = targets.plan_memo();
    let hit = memo
        .entries
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .lookup(&key);
    if let Some(planned) = hit {
        return planned.place(passes, views);
    }
    let planned = targets.plan_pass_uncached(spec, &frame_source)?;
    memo.insert(key, planned.clone());
    planned.place(passes, views)
}
