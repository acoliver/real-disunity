use std::sync::Arc;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MapFault {
    Busy,
    Layout,
    Unexpected,
    Repeated,
    Owner,
    Length,
    Read,
    Incomplete,
}

#[derive(Debug)]
pub(super) struct Owner(Arc<()>);
impl Owner {
    pub(super) fn new() -> Self {
        Self(Arc::new(()))
    }

    pub(super) fn share(&self) -> Self {
        Self(self.0.clone())
    }

    pub(super) fn same(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }
}

pub(super) enum Active<B> {
    Baseline(Tracker<B, 2>),
    Measured(Tracker<B, 3>),
}

impl<B: Eq> Active<B> {
    pub(super) fn require_vacant(slot: &mut Option<Self>) -> Result<(), MapFault> {
        if let Some(active) = slot {
            match active {
                Self::Baseline(t) => t.fault.get_or_insert(MapFault::Busy),
                Self::Measured(t) => t.fault.get_or_insert(MapFault::Busy),
            };
            Err(MapFault::Busy)
        } else {
            Ok(())
        }
    }

    pub(super) fn owner(&self) -> &Owner {
        match self {
            Self::Baseline(t) => &t.owner,
            Self::Measured(t) => &t.owner,
        }
    }

    pub(super) fn begin(&mut self, buffer: &B) -> Option<Owner> {
        match self {
            Self::Baseline(t) => t.begin(buffer),
            Self::Measured(t) => t.begin(buffer),
        }
    }

    pub(super) fn end(&mut self, buffer: &B, owner: Option<&Owner>, raw: Option<&[u8]>) {
        match self {
            Self::Baseline(t) => t.end(buffer, owner, raw),
            Self::Measured(t) => t.end(buffer, owner, raw),
        }
    }

    pub(super) fn confirm_terminal_started(
        &mut self,
        owner: &Owner,
        buffer: &B,
    ) -> Result<(), MapFault> {
        if !self.owner().same(owner) {
            return Err(MapFault::Owner);
        }
        match self {
            Self::Baseline(t) => t.confirm_terminal_started(buffer),
            Self::Measured(t) => t.confirm_terminal_started(buffer),
        }
    }

    pub(super) fn confirm_terminal_mapping(
        &mut self,
        owner: &Owner,
        buffer: &B,
        mapping: Option<&Owner>,
    ) -> Result<(), MapFault> {
        if !self.owner().same(owner) {
            return Err(MapFault::Owner);
        }
        match self {
            Self::Baseline(t) => t.confirm_terminal_mapping(buffer, mapping),
            Self::Measured(t) => t.confirm_terminal_mapping(buffer, mapping),
        }
    }
}

#[cfg(test)]
#[path = "arity_tests.rs"]
mod arity_tests;
#[cfg(test)]
#[path = "terminal_begin_tests.rs"]
mod terminal_begin_tests;
#[cfg(test)]
#[path = "terminal_owner_tests.rs"]
mod terminal_owner_tests;
pub(super) struct Tracker<B, const N: usize = 3> {
    pub(super) owner: Owner,
    expected: [(B, usize); N],
    slots: [Slot; N],
    fault: Option<MapFault>,
}

enum Slot {
    Waiting,
    Begun(Owner),
    Read(Vec<u8>),
}

impl<B: Eq, const N: usize> Tracker<B, N> {
    pub(super) fn new(expected: [(B, usize); N]) -> Result<Self, MapFault> {
        if !matches!(N, 2 | 3)
            || expected.iter().enumerate().any(|(i, (buffer, len))| {
                *len == 0 || expected[..i].iter().any(|(earlier, _)| earlier == buffer)
            })
        {
            return Err(MapFault::Layout);
        }
        Ok(Self {
            owner: Owner::new(),
            expected,
            slots: std::array::from_fn(|_| Slot::Waiting),
            fault: None,
        })
    }

    pub(super) fn begin(&mut self, buffer: &B) -> Option<Owner> {
        if self.fault.is_some() {
            return None;
        }
        let Ok(i) = self.slot(buffer) else {
            self.fault = Some(MapFault::Unexpected);
            return None;
        };
        if !matches!(self.slots[i], Slot::Waiting) {
            self.fault = Some(MapFault::Repeated);
            return None;
        }
        let owner = Owner::new();
        self.slots[i] = Slot::Begun(owner.share());
        Some(owner)
    }

    fn confirm_terminal_started(&mut self, buffer: &B) -> Result<(), MapFault> {
        if let Some(fault) = self.fault {
            return Err(fault);
        }
        let terminal = N - 1;
        let fault = if &self.expected[terminal].0 != buffer {
            MapFault::Unexpected
        } else if !matches!(self.slots[terminal], Slot::Begun(_))
            || self.slots[..terminal]
                .iter()
                .any(|slot| !matches!(slot, Slot::Waiting))
        {
            MapFault::Incomplete
        } else {
            return Ok(());
        };
        self.fault = Some(fault);
        Err(fault)
    }

    fn confirm_terminal_mapping(
        &mut self,
        buffer: &B,
        owner: Option<&Owner>,
    ) -> Result<(), MapFault> {
        self.confirm_terminal_started(buffer)?;
        if matches!(&self.slots[N - 1], Slot::Begun(expected) if owner.is_some_and(|owner| expected.same(owner)))
        {
            return Ok(());
        }
        self.fault = Some(MapFault::Owner);
        Err(MapFault::Owner)
    }

    pub(super) fn end(&mut self, buffer: &B, owner: Option<&Owner>, bytes: Option<&[u8]>) {
        if self.fault.is_none() {
            self.fault = self.record(buffer, owner, bytes).err();
        }
    }

    fn record(
        &mut self,
        buffer: &B,
        owner: Option<&Owner>,
        bytes: Option<&[u8]>,
    ) -> Result<(), MapFault> {
        let i = self.slot(buffer)?;
        match &self.slots[i] {
            Slot::Begun(expected) if owner.is_some_and(|owner| expected.same(owner)) => {}
            Slot::Read(_) => return Err(MapFault::Repeated),
            _ => return Err(MapFault::Owner),
        }
        let bytes = bytes.ok_or(MapFault::Read)?;
        if bytes.len() != self.expected[i].1 {
            return Err(MapFault::Length);
        }
        self.slots[i] = Slot::Read(bytes.to_vec());
        Ok(())
    }

    pub(super) fn finish(self) -> Result<[Vec<u8>; N], MapFault> {
        if let Some(fault) = self.fault {
            return Err(fault);
        }
        if self.slots.iter().any(|slot| !matches!(slot, Slot::Read(_))) {
            return Err(MapFault::Incomplete);
        }
        Ok(self.slots.map(|slot| match slot {
            Slot::Read(bytes) => bytes,
            _ => unreachable!("checked complete map set"),
        }))
    }

    fn slot(&self, buffer: &B) -> Result<usize, MapFault> {
        self.expected
            .iter()
            .position(|(expected, _)| expected == buffer)
            .ok_or(MapFault::Unexpected)
    }
}

#[cfg(test)]
#[path = "tests.rs"]
mod tests;
