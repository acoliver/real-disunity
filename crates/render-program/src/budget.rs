//! Descriptor-byte admission of every allocation the runtime holds, against render-gpu's
//! `AllocationSet` rules and one `AllocationBudget`.

use std::collections::HashMap;
use std::convert::Infallible;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use worldrunner_render_gpu::census::{CensusEntry, MemoryCensus, ResourceClass};
use worldrunner_render_gpu::configuration::{
    AllocationBudget, AllocationReservation, AllocationSet, ConfigurationError,
};
use worldrunner_render_gpu::submission::LeaseError;

use crate::error::ProgramError;

/// The renderer's reservation of the storage the runtime may use. Every allocation made under
/// it holds a share, so the renderer's bytes stay counted until the last of them is gone.
pub(crate) type Backing = Arc<AllocationReservation>;

/// Whether the runtime allocates under an arena's reservation.
#[derive(Default)]
enum Arena {
    /// No arena was opened: the runtime is bounded by its own budget alone.
    #[default]
    None,
    Open {
        id: u64,
        backing: Backing,
        /// The arena's reservation, which the census counts as the arena, not beside the
        /// runtime: it is the room the runtime's own allocations are made in.
        bytes: u64,
    },
    /// The arena retired or was dropped. What it admitted keeps its share, and nothing new is
    /// admitted, since it would hold storage nobody reserved.
    Closed,
}

/// What an allocation was made for, for the census of what the runtime holds.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Note {
    /// The label the resource was created under.
    pub(crate) label: String,
    /// Its shape when that tells the allocations apart, such as a texture's size and format.
    pub(crate) detail: String,
    /// Whether the owner also counts these bytes in the shared memory census.
    pub(crate) in_census: bool,
}

impl Note {
    pub(crate) fn new(label: &str, detail: impl Into<String>) -> Self {
        Self {
            label: label.to_owned(),
            detail: detail.into(),
            in_census: false,
        }
    }

    /// The same note for bytes the shared memory census counts too, so admission subtracts
    /// them from the census once.
    pub(crate) fn also_in_census(mut self) -> Self {
        self.in_census = true;
        self
    }
}

/// One live allocation set: the descriptor bytes it alone accounts for and its note.
struct Live {
    own: u64,
    /// The part of `own` the shared memory census counts too.
    counted: u64,
    note: Note,
    /// Keeps this set in the shared census until its reservation is dropped.
    _census: Option<CensusEntry>,
}

#[derive(Default)]
struct Held {
    next: u64,
    arena: Arena,
    arenas: u64,
    sets: HashMap<u64, Live>,
    bytes: u64,
    /// The part of `bytes` the shared memory census counts too.
    counted: u64,
    /// The most bytes held at once since the ledger was made.
    peak: u64,
}

/// The allocations of one kind that are live: how many, their bytes together and the largest.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Holding {
    pub label: String,
    pub detail: String,
    pub count: usize,
    pub bytes: u64,
    pub largest: u64,
}

/// The allocations that are live now: resources the runtime owns, released resources the GPU
/// may still be using, and the staging of readbacks and writes that their frames still hold.
#[derive(Clone, Default)]
pub(crate) struct Ledger(Arc<Mutex<Held>>);

fn lock(held: &Mutex<Held>) -> MutexGuard<'_, Held> {
    held.lock().unwrap_or_else(PoisonError::into_inner)
}

impl Ledger {
    /// Admits `set` on top of everything live, or refuses it and changes nothing. `census` is
    /// what the shared memory census counts now: the bytes of it that are not this ledger's own
    /// sit on the same device, so they come off `budget`.
    pub(crate) fn admit(
        &self,
        limits: &wgpu::Limits,
        budget: AllocationBudget,
        (memory_census, census): (&MemoryCensus, u64),
        set: &AllocationSet,
        note: Note,
    ) -> Result<Reservation, ProgramError> {
        let mut held = lock(&self.0);
        let (backing, arena) = match &held.arena {
            Arena::None => (None, 0),
            Arena::Open { backing, bytes, .. } => (Some(backing.clone()), *bytes),
            Arena::Closed => return Err(LeaseError::Expired.into()),
        };
        // The runtime's sets share no storage with one another, so their bytes add.
        let own = set
            .validate(limits)
            .map_err(|reason| refusal(ConfigurationError::Invalid(reason)))?;
        let total = held
            .bytes
            .checked_add(own)
            .ok_or(ProgramError::InvalidAllocation("allocation byte overflow"))?;
        let own_in_census = held.counted.saturating_add(arena);
        let budget = budget
            .0
            .saturating_sub(census.saturating_sub(own_in_census));
        if total > budget {
            return Err(refusal(ConfigurationError::Budget {
                required: total,
                budget,
            }));
        }
        // Inside an arena the census counts the arena whole, so a set it holds is counted only
        // when its owner counts it as well.
        let counted = if backing.is_some() && !note.in_census {
            0
        } else {
            own
        };
        let census_entry = (!note.in_census && backing.is_none()).then(|| {
            let class = if note.detail.is_empty() {
                ResourceClass::Uniform
            } else {
                ResourceClass::Texture
            };
            memory_census.track_owned(class, &note.label, own)
        });
        held.next += 1;
        let id = held.next;
        held.sets.insert(
            id,
            Live {
                own,
                counted,
                note,
                _census: census_entry,
            },
        );
        held.bytes = total;
        held.counted += counted;
        held.peak = held.peak.max(total);
        Ok(Reservation {
            ledger: self.clone(),
            id,
            _backing: backing,
        })
    }

    /// Makes `backing` the reservation later allocations are made under and returns the id
    /// that closes it again.
    ///
    /// # Errors
    /// Fails when allocations made before any arena are still held, since the reservation could
    /// not cover them and would be given back while they are live.
    pub(crate) fn open_arena(&self, backing: Backing, bytes: u64) -> Result<u64, ProgramError> {
        let mut held = lock(&self.0);
        if matches!(held.arena, Arena::None) && !held.sets.is_empty() {
            return Err(ProgramError::ArenaAfterAllocations { live: held.bytes });
        }
        held.arenas += 1;
        let id = held.arenas;
        held.arena = Arena::Open { id, backing, bytes };
        Ok(id)
    }

    /// Stops admitting allocations under arena `id`, unless a newer arena has replaced it.
    pub(crate) fn close_arena(&self, id: u64) {
        let mut held = lock(&self.0);
        if matches!(held.arena, Arena::Open { id: open, .. } if open == id) {
            held.arena = Arena::Closed;
        }
    }

    /// Whether both handles are the one ledger.
    pub(crate) fn same(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }

    pub(crate) fn live_bytes(&self) -> u64 {
        lock(&self.0).bytes
    }

    /// The bytes of `census` that are not this ledger's own.
    pub(crate) fn outside_bytes(&self, census: u64) -> u64 {
        let held = lock(&self.0);
        let arena = match &held.arena {
            Arena::Open { bytes, .. } => *bytes,
            Arena::None | Arena::Closed => 0,
        };
        census.saturating_sub(held.counted.saturating_add(arena))
    }

    pub(crate) fn peak_bytes(&self) -> u64 {
        lock(&self.0).peak
    }

    /// The live allocations grouped by label and detail, the greatest bytes first.
    pub(crate) fn holdings(&self) -> Vec<Holding> {
        let held = lock(&self.0);
        let mut groups: HashMap<(&str, &str), Holding> = HashMap::new();
        for live in held.sets.values() {
            let group = groups
                .entry((&live.note.label, &live.note.detail))
                .or_insert_with(|| Holding {
                    label: live.note.label.clone(),
                    detail: live.note.detail.clone(),
                    count: 0,
                    bytes: 0,
                    largest: 0,
                });
            group.count += 1;
            group.bytes += live.own;
            group.largest = group.largest.max(live.own);
        }
        let mut holdings: Vec<Holding> = groups.into_values().collect();
        holdings
            .sort_by(|a, b| (b.bytes, &a.label, &a.detail).cmp(&(a.bytes, &b.label, &b.detail)));
        holdings
    }
}

/// Holds an admitted allocation; dropping it returns the bytes to the budget.
pub(crate) struct Reservation {
    ledger: Ledger,
    id: u64,
    _backing: Option<Backing>,
}

impl Reservation {
    /// The descriptor bytes this reservation alone accounts for.
    pub(crate) fn bytes(&self) -> u64 {
        lock(&self.ledger.0)
            .sets
            .get(&self.id)
            .map_or(0, |live| live.own)
    }
}

impl Drop for Reservation {
    fn drop(&mut self) {
        let mut held = lock(&self.ledger.0);
        if let Some(live) = held.sets.remove(&self.id) {
            held.bytes = held.bytes.saturating_sub(live.own);
            held.counted = held.counted.saturating_sub(live.counted);
        }
    }
}

fn refusal(error: ConfigurationError<Infallible>) -> ProgramError {
    match error {
        ConfigurationError::Budget { required, budget } => {
            ProgramError::OverBudget { required, budget }
        }
        ConfigurationError::Invalid(reason) => ProgramError::InvalidAllocation(reason),
        ConfigurationError::TextureArrayLayers { .. } => {
            ProgramError::InvalidAllocation("texture array layers")
        }
        ConfigurationError::ForeignDevice => ProgramError::InvalidAllocation("foreign device"),
        ConfigurationError::Allocation(never) => match never {},
        ConfigurationError::Submission(error) => error.into(),
        ConfigurationError::Memory(refusal) => ProgramError::OverBudget {
            required: refusal.bytes,
            budget: refusal.free,
        },
    }
}
