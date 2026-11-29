//! Test-only hooks of this module's types, kept out of the production items.

use super::*;

pub(crate) fn record_pass(slot: worldrunner_render_post::PassSlot) {
    EXECUTED_PASSES.with_borrow_mut(|passes| passes.push(slot));
}
