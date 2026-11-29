//! Test-only hooks of this module's types, kept out of the production items.

/// The scene-viewer tests' instance is render-gpu's test instance: parallel test devices on the
/// production instance crashed inside the Vulkan loader (hub issue 12ae16c68a94).
pub(crate) fn windowless_instance() -> wgpu::Instance {
    worldrunner_render_gpu::test_support::test_instance()
}
