//! Test-only hooks of this module's types, kept out of the production items.

use super::*;

pub(crate) fn adapter_timing(renderer: &Renderer) -> (wgpu::Features, wgpu::Backend) {
    let context = &renderer.context;
    let supported = context.adapter().features() & wgpu::Features::TIMESTAMP_QUERY;
    let enabled = context.device().features() & wgpu::Features::TIMESTAMP_QUERY;
    assert_eq!(
        enabled, supported,
        "requested supported timestamps must be enabled"
    );
    (supported, context.adapter().get_info().backend)
}
