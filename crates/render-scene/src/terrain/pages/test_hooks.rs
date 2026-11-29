//! Test-only hooks of this module's types, kept out of the production items.

use super::*;

pub(crate) fn kernel_modules_compiled() -> u64 {
    KERNEL_MODULES.with(std::cell::Cell::get)
}
