use super::RendererView;

/// Whether two views have the same renderer content, regardless of world placement.
pub(super) fn same_content(a: &RendererView, b: &RendererView) -> bool {
    a.component == b.component
        && a.mesh == b.mesh
        && a.layer == b.layer
        && a.rendering_layer_mask == b.rendering_layer_mask
        && a.shadow_casting_mode == b.shadow_casting_mode
        && a.materials == b.materials
        && a.render_queue == b.render_queue
        && a.sorting_layer == b.sorting_layer
        && a.sorting_order == b.sorting_order
        && a.property_block == b.property_block
        && a.slot_blocks == b.slot_blocks
}
