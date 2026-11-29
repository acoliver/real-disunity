//! Test-only hooks of this module's types, kept out of the production impls.

use super::*;

impl Plan {
    /// A plan of `ranges` held by nothing but itself.
    pub fn new(ranges: &[SelectedRange]) -> Option<Self> {
        let mut plan = Self::default();
        plan.fill(ranges, &mut Vec::new()).then_some(plan)
    }

    /// The runs of [`Plan::runs_into`] in a new list.
    pub fn runs(&self, base: impl FnMut(BatchKey) -> u32) -> Vec<Run> {
        let mut runs = Vec::new();
        self.runs_into(base, &mut Vec::new(), &mut runs);
        runs
    }
}

impl Workspace {
    /// Where each list lives and how much it can hold: the order, groups, copies, keys, merged
    /// runs and runs.
    pub fn buffers(&self) -> [(usize, usize); 6] {
        fn of<T>(list: &Vec<T>) -> (usize, usize) {
            (list.as_ptr() as usize, list.capacity())
        }
        [
            of(&self.order),
            of(&self.plan.groups),
            of(&self.plan.copies),
            of(&self.keys),
            of(&self.merged),
            of(&self.runs),
        ]
    }
}
