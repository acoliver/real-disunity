//! Test-only hooks of this module's types, kept out of the production items.

use super::*;

/// The composed source of each surface over `base`, in the order plain, pages, layered, layered
/// pages, for tests that check every source a context can draw.
pub(crate) fn test_sources(base: &str) -> [String; 4] {
    use super::super::Surface;
    [
        Surface::Plain,
        Surface::Pages,
        Surface::Layered,
        Surface::LayeredPages,
    ]
    .map(|surface| compose(surface, base))
}
