use worldrunner_render_plan::SceneBlendKind;

use wgpu::{BlendComponent, BlendFactor, BlendOperation, BlendState};

pub(super) fn blend_state(kind: SceneBlendKind) -> BlendState {
    match kind {
        SceneBlendKind::Straight => BlendState::ALPHA_BLENDING,
        SceneBlendKind::Premultiplied => BlendState::PREMULTIPLIED_ALPHA_BLENDING,
        SceneBlendKind::Additive => BlendState {
            color: BlendComponent {
                src_factor: BlendFactor::SrcAlpha,
                dst_factor: BlendFactor::One,
                operation: BlendOperation::Add,
            },
            alpha: BlendComponent {
                src_factor: BlendFactor::Zero,
                dst_factor: BlendFactor::One,
                operation: BlendOperation::Add,
            },
        },
    }
}
