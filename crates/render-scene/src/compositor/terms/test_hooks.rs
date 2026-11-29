//! Test-only hooks of this module's types, kept out of the production items.

use super::*;

/// The term sources of a frozen forward source, which has only the ordinary shading body.
pub(crate) fn frozen_term_sources(
    stock: ForwardSources<'_>,
    term: CaptureTerm,
) -> ForwardSourceSet {
    split_term_sources(stock, term, None)
}
