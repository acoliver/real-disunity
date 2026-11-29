//! Test-only hooks of this module's types, kept out of the production items.

use super::*;

pub(crate) fn resolve_source(levels: usize) -> String {
    resolve_source_variant(levels, false)
}

pub(crate) fn sampled_resolve_source(levels: usize, samples: u32, water: bool) -> String {
    sampled_resolve_source_variant(levels, samples, water, false)
}

pub(crate) fn configured_resolve_source(
    levels: usize,
    samples: u32,
    water: bool,
    ao: bool,
    ao_input: (
        worldrunner_render_plan::SceneSsaoReceiver,
        wgpu::TextureFormat,
    ),
) -> String {
    configured_resolve_source_variant(levels, samples, water, ao, ao_input, false)
}
