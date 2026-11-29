//! Test-only hooks of this module's types, kept out of the production items.

use super::*;

/// How many snapshots this thread keeps.
pub(crate) fn kept() -> usize {
    SNAPSHOTS.with_borrow(Vec::len)
}
