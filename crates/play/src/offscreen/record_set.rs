//! The records one work item maps to, without a heap allocation for a single record.

use worldrunner_render_program::unity::offscreen::frame::Record;

/// The records one work item maps to: none, one, or a list.
pub(super) enum RecordSet {
    None,
    One(Record),
    Many(Vec<Record>),
}

impl RecordSet {
    /// Whether the set holds no record.
    pub(super) const fn is_empty(&self) -> bool {
        match self {
            RecordSet::None => true,
            RecordSet::One(_) => false,
            RecordSet::Many(records) => records.is_empty(),
        }
    }

    /// The number of records the set holds.
    pub(super) fn len(&self) -> usize {
        match self {
            RecordSet::None => 0,
            RecordSet::One(_) => 1,
            RecordSet::Many(records) => records.len(),
        }
    }

    /// Visits each record mutably in order.
    pub(super) fn each_mut(&mut self, mut visit: impl FnMut(&mut Record)) {
        match self {
            RecordSet::None => {}
            RecordSet::One(record) => visit(record),
            RecordSet::Many(records) => {
                for record in records {
                    visit(record);
                }
            }
        }
    }
}
