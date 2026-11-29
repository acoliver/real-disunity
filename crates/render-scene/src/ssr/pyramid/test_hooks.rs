//! Test-only hooks of this module's types, kept out of the production items.

use super::*;

/// The resolve over `extents` of a `source` built for as many levels, counting the bindings
/// after its reflection levels from the source.
pub(crate) fn resolve_source(source: String, extents: &[[u32; 2]], samples: u32) -> String {
    let first = extents.len() + 5;
    let trailing = (first..first + super::super::gpu::trailing_bindings(true, true))
        .take_while(|binding| source.contains(&format!("@binding({binding})")))
        .count();
    resolve_source_variant(source, extents, samples, false, trailing)
}
