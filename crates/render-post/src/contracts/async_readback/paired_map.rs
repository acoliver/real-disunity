use std::cell::RefCell;
use std::marker::PhantomData;
use std::rc::Rc;

mod state;
pub use state::MapFault;
use state::{Active, Tracker};

thread_local! {
    static TRACKED: RefCell<Option<Active<wgpu::Buffer>>> = const { RefCell::new(None) };
}

pub(super) struct ReadOwner(state::Owner);

/// Collects the original whole-buffer maps on the caller thread. Arm once all
/// copy destinations are known and before any of their maps can begin.
pub struct PairedMaps<const N: usize = 3> {
    owner: state::Owner,
    thread: PhantomData<Rc<()>>,
}

impl PairedMaps<3> {
    /// Expects atlas, pre-overlay, and terminal staging in that role order.
    pub fn arm(expected: [(wgpu::Buffer, usize); 3]) -> Result<Self, MapFault> {
        Self::arm_active(expected, Active::Measured)
    }

    /// Takes the untouched bytes, including every padding byte, exactly once.
    pub fn finish(self) -> Result<[Vec<u8>; 3], MapFault> {
        match self.take() {
            Some(Active::Measured(tracker)) => tracker.finish(),
            _ => Err(MapFault::Owner),
        }
    }
}

impl PairedMaps<2> {
    /// Expects only pre-overlay and terminal staging in that role order.
    pub fn arm_baseline(expected: [(wgpu::Buffer, usize); 2]) -> Result<Self, MapFault> {
        Self::arm_active(expected, Active::Baseline)
    }

    /// Takes the untouched bytes, including every padding byte, exactly once.
    pub fn finish_baseline(self) -> Result<[Vec<u8>; 2], MapFault> {
        match self.take() {
            Some(Active::Baseline(tracker)) => tracker.finish(),
            _ => Err(MapFault::Owner),
        }
    }
}

impl<const N: usize> PairedMaps<N> {
    fn arm_active(
        expected: [(wgpu::Buffer, usize); N],
        route: impl FnOnce(Tracker<wgpu::Buffer, N>) -> Active<wgpu::Buffer>,
    ) -> Result<Self, MapFault> {
        TRACKED.with_borrow_mut(|active| {
            Active::require_vacant(active)?;
            let usage = wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST;
            if expected.iter().any(|(buffer, size)| {
                buffer.usage() != usage
                    || u64::try_from(*size) != Ok(buffer.size())
                    || !buffer.size().is_multiple_of(wgpu::COPY_BUFFER_ALIGNMENT)
            }) {
                return Err(MapFault::Layout);
            }
            let tracker = route(Tracker::new(expected)?);
            let owner = tracker.owner().share();
            *active = Some(tracker);
            Ok(Self {
                owner,
                thread: PhantomData,
            })
        })
    }

    /// Confirms that the original terminal map is registered on this exact buffer and
    /// no auxiliary map has started. Call after inspecting the original Pending row.
    /// This does not consume bytes or prove that the map callback has succeeded.
    pub fn confirm_terminal_started(&self, buffer: &wgpu::Buffer) -> Result<(), MapFault> {
        TRACKED.with_borrow_mut(|active| {
            active
                .as_mut()
                .ok_or(MapFault::Owner)?
                .confirm_terminal_started(&self.owner, buffer)
        })
    }

    /// Authenticates the Pending row's live map against the scope's terminal lane.
    pub fn confirm_terminal_mapping(&self, mapping: &super::AsyncReadback) -> Result<(), MapFault> {
        let owner = mapping.pending.as_ref().and(mapping.read_owner.as_ref());
        TRACKED.with_borrow_mut(|active| {
            active
                .as_mut()
                .ok_or(MapFault::Owner)?
                .confirm_terminal_mapping(&self.owner, &mapping.buffer, owner.map(|owner| &owner.0))
        })
    }

    fn take(&self) -> Option<Active<wgpu::Buffer>> {
        TRACKED.with_borrow_mut(|active| {
            if active
                .as_ref()
                .is_some_and(|tracker| tracker.owner().same(&self.owner))
            {
                active.take()
            } else {
                None
            }
        })
    }
}

impl<const N: usize> Drop for PairedMaps<N> {
    fn drop(&mut self) {
        drop(self.take());
    }
}

pub(super) fn begun(buffer: &wgpu::Buffer) -> Option<ReadOwner> {
    TRACKED.with_borrow_mut(|active| active.as_mut()?.begin(buffer).map(ReadOwner))
}

pub(super) fn read(buffer: &wgpu::Buffer, owner: Option<&ReadOwner>, raw: Option<&[u8]>) {
    TRACKED.with_borrow_mut(|active| {
        if let Some(tracker) = active {
            tracker.end(buffer, owner.map(|owner| &owner.0), raw);
        }
    });
}
