//! The memo [`GameTargets::plan_pass`](super::GameTargets::plan_pass) keeps: a game's pass
//! specs, source attachments and targets rarely change between frames, so the plan a pass
//! computes once is reused until any input to it changes.
//!
//! One memo belongs to one renderer generation's target store, shared by every clone of its
//! [`GameTargets`](super::GameTargets), so the ordinary and the depth-prefix feature of one
//! generation and every frame of it plan through it. The memo never invalidates itself: a key
//! whose inputs changed is a miss, and its entry stays for a frame that returns to the same
//! inputs. A hit places the memoized plan exactly as a miss places the one it computed: the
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
//! - The frame's pass list, as the entries it lists. The walk places the pass it plans in the
//!   frame's place and orders it against the entries already listed, so the entries decide the
//!   plan's place: a plan of one list is not a plan of another.
//! - The source pass of the place, by its slot and occurrence and its colour and depth
//!   attachment declarations. The walk reads exactly that one pass from the list: the slot names
//!   the source (the depth/normal prepass after the depth prepass, Opaque everywhere else), and
//!   the plan copies the source's colour and depth declarations into its own. What the other
//!   listed passes attach and load belongs to the frame's ordering and load reconciliation,
//!   which run over the list after every plan and read the passes as they are then.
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
use std::collections::HashMap;
use std::hash::{BuildHasherDefault, Hasher};
use std::sync::atomic::AtomicU64;
use std::sync::atomic::Ordering;
use worldrunner_render_post::{
    AttachmentDeclaration, AttachmentLoad, FeaturePass, FrameError, GamePlace, PassDeclaration,
    PassEntry, PassSlot, PlanningViews, ResourceRef,
};

/// The cheap per-key hasher of one frame's plan keys, on the reasoning of
/// `render_post::plan_hash`, which is private to that crate: the keys are the host's own
/// declarations within one process, so the hasher does not resist chosen-key collisions.
#[derive(Default)]
struct MemoHasher(u64);

const MULTIPLIER: u64 = 0xf135_7aea_2e62_a9c5;

impl MemoHasher {
    fn fold(&mut self, word: u64) {
        self.0 = (self.0.rotate_left(5) ^ word).wrapping_mul(MULTIPLIER);
    }
}

impl Hasher for MemoHasher {
    fn write(&mut self, bytes: &[u8]) {
        let mut words = bytes.chunks_exact(8);
        for word in words.by_ref() {
            self.fold(u64::from_le_bytes(
                word.try_into().expect("an eight byte chunk"),
            ));
        }
        let tail = words.remainder();
        if !tail.is_empty() {
            let mut padded = [0; 8];
            padded[..tail.len()].copy_from_slice(tail);
            self.fold(u64::from_le_bytes(padded));
        }
    }

    fn write_u8(&mut self, value: u8) {
        self.fold(u64::from(value));
    }

    fn write_u32(&mut self, value: u32) {
        self.fold(u64::from(value));
    }

    fn write_u64(&mut self, value: u64) {
        self.fold(value);
    }

    fn write_usize(&mut self, value: usize) {
        self.fold(value as u64);
    }

    fn finish(&self) -> u64 {
        // The multiply mixes upward, so the low bits the table indexes by are the poorest.
        self.0.rotate_left(26)
    }
}

type MemoMap<K, V> = HashMap<K, V, BuildHasherDefault<MemoHasher>>;

/// The written state the frame's queries answer with, in store order: each persistent backing's
/// position and its start flags. Outside a frame these are the published flags.
type WrittenState = Vec<(usize, Vec<bool>)>;

/// One memo key: everything `plan_pass` reads.
#[derive(PartialEq, Eq, Hash)]
struct Key {
    /// The frame's pass list as entries, in order.
    list: Vec<PassEntry>,
    /// The source pass of the place: the one pass whose attachments the walk reads, and
    /// `None` when the frame lists none, which the walk refuses by the slot's name.
    source: Option<PassShape>,
    /// The declared targets of the generation, in store order.
    targets: Vec<TargetShape>,
    /// The persistent backings' written state, in store order.
    written: WrittenState,
    snapshots: SnapshotReads,
    spec: GamePassSpec,
}

/// The source pass of the place as the key holds it: the slot and occurrence the planning walk
/// finds by, and the colour and depth attachment declarations a plan copies into its own.
#[derive(Clone, PartialEq, Eq, Hash)]
struct PassShape {
    slot: PassSlot,
    occurrence: u32,
    color: Option<AttachmentShape>,
    depth: Option<AttachmentShape>,
}

/// One attachment declaration as the key holds it.
#[derive(Clone, PartialEq, Eq, Hash)]
struct AttachmentShape {
    resource: ResourceRef,
    format: wgpu::TextureFormat,
    size: [u32; 2],
    samples: u32,
    load: LoadShape,
    read_only: bool,
}

/// An attachment load as the key holds it, with the clear value where the load is one.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
struct LoadShape {
    kind: u8,
    clear: u32,
}

impl LoadShape {
    const fn load() -> Self {
        Self { kind: 0, clear: 0 }
    }

    const fn clear_color(bits: u32) -> Self {
        Self {
            kind: 1,
            clear: bits,
        }
    }

    const fn clear_depth(bits: u32) -> Self {
        Self {
            kind: 2,
            clear: bits,
        }
    }
}

/// One declared target's backing as the key holds it.
#[derive(Clone, PartialEq, Eq)]
pub(super) struct TargetShape {
    name: &'static str,
    format: wgpu::TextureFormat,
    extent: [u32; 2],
    layers: u32,
    mips: u32,
    lifetime: TargetLifetime,
    usage: u32,
}

/// The memo of one renderer generation, one per target store. The map is behind a mutex because
/// [`GameTargets`] is cloned and shared; a frame plans on one thread and holds no lock across the
/// planning walk.
#[derive(Default)]
pub(super) struct PlanMemo {
    entries: std::sync::Mutex<MemoMap<Key, PlannedPass>>,
    /// The plans the memo computed, which the tests count.
    computations: AtomicU64,
}

impl PlanMemo {
    /// The plans computed since the memo was made, which the tests count.
    #[cfg(test)]
    pub(super) fn computations(&self) -> u64 {
        self.computations.load(Ordering::Relaxed)
    }

    /// Records the plan of `key`, counting the computation.
    fn insert(&self, key: Key, entry: PlannedPass) {
        self.computations.fetch_add(1, Ordering::Relaxed);
        // A panic while the lock was held leaves the memo as it was.
        self.entries
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .insert(key, entry);
    }
}

impl Key {
    fn of(
        targets: &GameTargets,
        written: WrittenState,
        passes: &[PassDeclaration],
        source: Option<PassShape>,
        spec: &GamePassSpec,
    ) -> Self {
        Self {
            list: passes.iter().map(PassDeclaration::entry).collect(),
            source,
            targets: targets.store().backing_shapes(),
            written,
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
            depth: pass.depth.as_ref().map(AttachmentShape::of),
        }
    }
}

impl AttachmentShape {
    fn of(attachment: &AttachmentDeclaration) -> Self {
        let load = match &attachment.load {
            AttachmentLoad::Load => LoadShape::load(),
            AttachmentLoad::ClearColor(color) => {
                // The clear colour is one f64 per channel; folding the high words with the
                // low ones distinguishes two clears that differ in any channel.
                let fold = |bits: f64| {
                    let bits = bits.to_bits();
                    let (high, low) = ((bits >> 32) as u32, u32::try_from(bits).unwrap_or(0));
                    high ^ low.rotate_left(16)
                };
                LoadShape::clear_color(
                    fold(color.r)
                        ^ fold(color.g).rotate_left(8)
                        ^ fold(color.b).rotate_left(16)
                        ^ fold(color.a).rotate_left(24),
                )
            }
            AttachmentLoad::ClearDepth(depth) => LoadShape::clear_depth(depth.to_bits()),
        };
        Self {
            resource: attachment.resource,
            format: attachment.format,
            size: attachment.size,
            samples: attachment.samples,
            load,
            read_only: attachment.read_only,
        }
    }
}

impl std::hash::Hash for TargetShape {
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.name.hash(state);
        self.format.hash(state);
        self.extent.hash(state);
        self.layers.hash(state);
        self.mips.hash(state);
        state.write_u8(match self.lifetime {
            TargetLifetime::PerFrame => 0,
            TargetLifetime::Persistent => 1,
        });
        state.write_u64(u64::from(self.usage));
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
    let written = targets.written_state();
    let memo = targets.plan_memo();
    // The key holds the list's entries and the source pass, the two things the walk reads of
    // the list; the other passes' attachments belong to the frame's load reconciliation, which
    // runs over the list after every plan.
    let source = match spec.place {
        GamePlace::AfterDepthPrepass => PassSlot::DepthNormalPrepass,
        _ => PassSlot::Opaque,
    };
    let key = Key::of(
        targets,
        written,
        passes,
        passes
            .iter()
            .find(|pass| pass.slot == source)
            .map(PassShape::of),
        spec,
    );
    let hit = memo
        .entries
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .get(&key)
        .cloned();
    if let Some(planned) = hit {
        return planned.place(passes, views);
    }
    let planned = targets.plan_pass_uncached(spec, passes)?;
    memo.insert(key, planned.clone());
    planned.place(passes, views)
}
