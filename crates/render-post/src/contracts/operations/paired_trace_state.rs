#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Invocation(pub u64);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TraceRow {
    pub invocation: Invocation,
    pub ordinal: usize,
    pub role: u64,
}

#[derive(Clone, Copy)]
struct ActiveInvocation {
    id: Invocation,
    root: u64,
    transaction: u64,
    expected_count: usize,
    next_ordinal: usize,
}

pub struct TraceState {
    root: Option<(u64, u64)>,
    active: Vec<ActiveInvocation>,
    seen_invocations: Vec<Invocation>,
    rows: Vec<TraceRow>,
    faulted: bool,
    checked_delegation: bool,
    encode_count: u32,
    expected_packet: Option<bool>,
}

impl TraceState {
    pub fn new() -> Self {
        Self {
            root: None,
            active: Vec::new(),
            seen_invocations: Vec::new(),
            rows: Vec::new(),
            faulted: false,
            checked_delegation: false,
            encode_count: 0,
            expected_packet: None,
        }
    }

    pub fn expect_packet(&mut self, present: bool) -> bool {
        if self.root.is_some() || self.expected_packet.is_some() {
            return self.fail();
        }
        self.expected_packet = Some(present);
        true
    }

    pub fn arm(&mut self, root: u64, transaction: u64) -> bool {
        if self.root.is_some() || root == 0 || transaction == 0 {
            return self.fail();
        }
        self.root = Some((root, transaction));
        true
    }

    pub fn refusal(&mut self) {
        self.fail();
    }

    pub fn checked_delegation(&mut self) -> bool {
        if self.root.is_none()
            || self.faulted
            || self.checked_delegation
            || self.expected_packet == Some(false)
            || (self.expected_packet == Some(true)
                && (!self.active.is_empty() || self.encode_count != 0))
        {
            return self.fail();
        }
        self.checked_delegation = true;
        true
    }

    pub fn begin(
        &mut self,
        invocation: Invocation,
        root: u64,
        transaction: u64,
        expected_count: usize,
    ) -> Result<(), ()> {
        if self.faulted
            || self.root != Some((root, transaction))
            || self.encode_count == u32::MAX
            || self.seen_invocations.contains(&invocation)
            || self.expected_packet == Some(false)
            || (self.expected_packet == Some(true) && !self.checked_delegation)
            || (self.expected_packet == Some(true) && self.encode_count != 0)
        {
            self.fail();
            return Err(());
        }
        self.encode_count += 1;
        if self.expected_packet == Some(true) {
            self.checked_delegation = false;
        }
        self.seen_invocations.push(invocation);
        self.active.push(ActiveInvocation {
            id: invocation,
            root,
            transaction,
            expected_count,
            next_ordinal: 0,
        });
        Ok(())
    }

    pub fn append(
        &mut self,
        invocation: Invocation,
        root: u64,
        transaction: u64,
        local_index: usize,
        role: u64,
    ) -> Result<(), ()> {
        let valid = self.active.last().is_some_and(|active| {
            !self.faulted
                && active.id == invocation
                && active.root == root
                && active.transaction == transaction
                && local_index == active.next_ordinal
                && active.next_ordinal < active.expected_count
        });
        if !valid {
            self.fail();
            return Err(());
        }
        let Some(active) = self.active.last_mut() else {
            self.fail();
            return Err(());
        };
        let Some(next_ordinal) = active.next_ordinal.checked_add(1) else {
            self.fail();
            return Err(());
        };
        self.rows.push(TraceRow {
            invocation,
            ordinal: local_index,
            role,
        });
        active.next_ordinal = next_ordinal;
        Ok(())
    }

    pub fn finish(&mut self, invocation: Invocation) -> Result<(), ()> {
        if self.faulted
            || self.active.last().is_none_or(|active| {
                active.id != invocation || active.next_ordinal != active.expected_count
            })
        {
            self.fail();
            return Err(());
        }
        self.active.pop();
        Ok(())
    }

    pub fn abort(&mut self, invocation: Invocation) {
        if self
            .active
            .last()
            .is_some_and(|active| active.id == invocation)
        {
            self.active.pop();
        }
        self.fail();
    }

    pub fn accept(&self) -> bool {
        let packet_count_matches = match self.expected_packet {
            Some(true) => self.encode_count() == 1,
            Some(false) => self.encode_count() == 0,
            None => self.encode_count() > 0,
        };
        self.root.is_some() && packet_count_matches && !self.faulted && self.active.is_empty()
    }

    pub fn encode_count(&self) -> u32 {
        self.encode_count
    }

    pub fn rows(&self) -> &[TraceRow] {
        &self.rows
    }

    fn fail(&mut self) -> bool {
        self.faulted = true;
        self.rows.clear();
        false
    }
}

#[cfg(test)]
mod tests {
    use super::{Invocation, TraceState};

    fn armed(expected_packet: Option<bool>) -> TraceState {
        let mut trace = TraceState::new();
        if let Some(present) = expected_packet {
            assert!(trace.expect_packet(present));
        }
        assert!(trace.arm(12, 34));
        trace
    }

    #[test]
    fn present_packet_requires_checked_delegation_before_nonempty_invocation() {
        let mut trace = armed(Some(true));
        assert!(trace.checked_delegation());
        let invocation = Invocation(56);
        assert_eq!(trace.begin(invocation, 12, 34, 1), Ok(()));
        assert_eq!(trace.append(invocation, 12, 34, 0, 78), Ok(()));
        assert_eq!(trace.finish(invocation), Ok(()));
        assert!(trace.accept());
    }

    #[test]
    fn present_empty_packet_requires_checked_delegation() {
        let mut trace = armed(Some(true));
        assert!(trace.checked_delegation());
        let invocation = Invocation(56);
        assert_eq!(trace.begin(invocation, 12, 34, 0), Ok(()));
        assert_eq!(trace.finish(invocation), Ok(()));
        assert!(trace.accept());
    }

    #[test]
    fn direct_present_nonempty_and_empty_invocations_refuse() {
        for expected_count in [0, 1] {
            let mut trace = armed(Some(true));
            assert_eq!(trace.begin(Invocation(56), 12, 34, expected_count), Err(()));
            assert!(!trace.accept());
        }
    }

    #[test]
    fn checked_delegation_after_first_encode_refuses_stickily() {
        let mut trace = armed(Some(true));
        let invocation = Invocation(56);
        assert_eq!(trace.begin(invocation, 12, 34, 0), Err(()));
        assert!(!trace.checked_delegation());
        assert!(!trace.accept());
    }

    #[test]
    fn absent_packet_rejects_checked_delegation_without_encode() {
        let mut trace = armed(Some(false));
        assert!(!trace.checked_delegation());
        assert!(!trace.accept());
    }

    #[test]
    fn duplicate_checked_delegation_refuses_stickily() {
        let mut trace = armed(Some(true));
        assert!(trace.checked_delegation());
        assert!(!trace.checked_delegation());
        assert_eq!(trace.begin(Invocation(56), 12, 34, 0), Err(()));
        assert!(!trace.accept());
    }

    #[test]
    fn caught_begin_and_finish_failures_remain_sticky() {
        let mut trace = armed(Some(true));
        assert!(trace.checked_delegation());
        let invocation = Invocation(56);
        assert_eq!(trace.begin(invocation, 12, 34, 1), Ok(()));
        assert_eq!(trace.finish(invocation), Err(()));
        assert!(!trace.accept());

        let mut trace = armed(Some(true));
        assert!(trace.checked_delegation());
        assert_eq!(trace.begin(invocation, 12, 34, 0), Ok(()));
        assert_eq!(trace.finish(invocation), Ok(()));
        assert!(!trace.checked_delegation());
        assert!(!trace.accept());
    }

    #[test]
    fn absent_packet_without_operations_remains_valid() {
        assert!(armed(Some(false)).accept());
    }

    #[test]
    fn generic_direct_and_nested_invocations_remain_unrestricted() {
        let mut direct = armed(None);
        let invocation = Invocation(56);
        assert_eq!(direct.begin(invocation, 12, 34, 0), Ok(()));
        assert_eq!(direct.finish(invocation), Ok(()));
        assert!(direct.accept());

        let mut nested = armed(None);
        let outer = Invocation(57);
        let inner = Invocation(58);
        assert_eq!(nested.begin(outer, 12, 34, 1), Ok(()));
        assert_eq!(nested.begin(inner, 12, 34, 0), Ok(()));
        assert_eq!(nested.finish(inner), Ok(()));
        assert_eq!(nested.append(outer, 12, 34, 0, 79), Ok(()));
        assert_eq!(nested.finish(outer), Ok(()));
        assert!(nested.accept());
    }
}
