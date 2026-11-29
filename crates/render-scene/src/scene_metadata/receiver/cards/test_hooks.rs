//! Test-only hooks of this module's types, kept out of the production items.

use super::*;

pub(crate) fn reference(source: &str) -> String {
    let body = function(source, "scene_card_shade");
    let baseline = include_str!("../../../shader/card_rejection_reference.wgsl")
        .trim_end()
        .anchored("scene_metadata::receiver::cards::reference", 1, "var input = original;", "scene_receiver_pixel = vec2<i32>(original.clip_position.xy);\n    var input = original;")
        .anchored("scene_metadata::receiver::cards::reference", 1, "scene_prepare_card_shadow(input.world_position, -projected.normal)", "scene_receiver_back_card(input.world_position, -projected.normal)");
    source.anchored(
        "scene_metadata::receiver::cards::reference",
        1,
        body,
        &baseline,
    )
}
