use super::RendererView;

/// Whether two views have the same renderer content, regardless of world placement.
pub(super) fn same_content(a: &RendererView, b: &RendererView) -> bool {
    let RendererView {
        component: a_component,
        local_to_world: _,
        mesh: a_mesh,
        layer: a_layer,
        rendering_layer_mask: a_rendering_layer_mask,
        shadow_casting_mode: a_shadow_casting_mode,
        materials: a_materials,
        render_queue: a_render_queue,
        sorting_layer: a_sorting_layer,
        sorting_order: a_sorting_order,
        sorting_fudge: a_sorting_fudge,
        sort_key: a_sort_key,
        group_origin: _,
        property_block: a_property_block,
        slot_blocks: a_slot_blocks,
    } = a;
    let RendererView {
        component: b_component,
        local_to_world: _,
        mesh: b_mesh,
        layer: b_layer,
        rendering_layer_mask: b_rendering_layer_mask,
        shadow_casting_mode: b_shadow_casting_mode,
        materials: b_materials,
        render_queue: b_render_queue,
        sorting_layer: b_sorting_layer,
        sorting_order: b_sorting_order,
        sorting_fudge: b_sorting_fudge,
        sort_key: b_sort_key,
        group_origin: _,
        property_block: b_property_block,
        slot_blocks: b_slot_blocks,
    } = b;
    a_component == b_component
        && a_mesh == b_mesh
        && a_layer == b_layer
        && a_rendering_layer_mask == b_rendering_layer_mask
        && a_shadow_casting_mode == b_shadow_casting_mode
        && a_materials == b_materials
        && a_render_queue == b_render_queue
        && a_sorting_layer == b_sorting_layer
        && a_sorting_order == b_sorting_order
        && a_sorting_fudge.to_bits() == b_sorting_fudge.to_bits()
        && a_sort_key == b_sort_key
        && a_property_block == b_property_block
        && a_slot_blocks == b_slot_blocks
}
