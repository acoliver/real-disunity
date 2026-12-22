//! Explicit encodings of object pipeline state for the stock digest's adapter rows.
//!
//! An object program's pipeline is the context's target signature plus its `RenderState` for the
//! program's key; the runtime draws objects as triangle lists with the key's raster state
//! (`render-program/src/packet.rs:428,604`). Every field is written explicitly, with a byte per
//! enum variant, so a new field or variant fails to compile or changes the digest.
use crate::object::program::Context;
use crate::pipeline::PipelineKey;
use crate::stock_digest_tests::{
    count, push_bool, push_compare_function, push_f32, push_u8, push_u32, push_u64,
};
use worldrunner_render_program::state::{
    ColorState, DepthState, RasterState, RenderState, StencilState,
};

/// The explicit byte of an attachment format. Every renderable format the rendering crates name
/// is listed; any other is a new attachment and needs its own byte here.
fn push_format(bytes: &mut Vec<u8>, format: wgpu::TextureFormat) {
    use wgpu::TextureFormat as F;
    let byte = match format {
        F::Rgba16Float => 0,
        F::Rgba8Unorm => 1,
        F::Rgba8UnormSrgb => 2,
        F::Bgra8Unorm => 3,
        F::Bgra8UnormSrgb => 4,
        F::Rg16Float => 5,
        F::R16Float => 6,
        F::R32Float => 7,
        F::Rgba32Float => 8,
        F::R8Unorm => 9,
        F::Rg8Unorm => 10,
        F::R32Uint => 11,
        F::Depth16Unorm => 12,
        F::Depth24Plus => 13,
        F::Depth24PlusStencil8 => 14,
        F::Depth32Float => 15,
        F::Depth32FloatStencil8 => 16,
        F::R8Uint => 17,
        F::R16Uint => 18,
        F::Rgba8Uint => 19,
        F::Rgba8Sint => 20,
        F::Rgba8Snorm => 21,
        F::Rgba32Uint => 22,
        F::Rg32Float => 23,
        F::Rg11b10Ufloat => 24,
        F::Rgb10a2Unorm => 25,
        F::Stencil8 => 26,
        other => panic!("attachment format {other:?} needs its own byte in the stock digest"),
    };
    push_u8(bytes, byte);
}

fn push_blend_factor(bytes: &mut Vec<u8>, factor: wgpu::BlendFactor) {
    use wgpu::BlendFactor as B;
    push_u8(
        bytes,
        match factor {
            B::Zero => 0,
            B::One => 1,
            B::Src => 2,
            B::OneMinusSrc => 3,
            B::SrcAlpha => 4,
            B::OneMinusSrcAlpha => 5,
            B::Dst => 6,
            B::OneMinusDst => 7,
            B::DstAlpha => 8,
            B::OneMinusDstAlpha => 9,
            B::SrcAlphaSaturated => 10,
            B::Constant => 11,
            B::OneMinusConstant => 12,
            B::Src1 => 13,
            B::OneMinusSrc1 => 14,
            B::Src1Alpha => 15,
            B::OneMinusSrc1Alpha => 16,
        },
    );
}

fn push_blend_component(bytes: &mut Vec<u8>, component: wgpu::BlendComponent) {
    let wgpu::BlendComponent {
        src_factor,
        dst_factor,
        operation,
    } = component;
    push_blend_factor(bytes, src_factor);
    push_blend_factor(bytes, dst_factor);
    push_u8(
        bytes,
        match operation {
            wgpu::BlendOperation::Add => 0,
            wgpu::BlendOperation::Subtract => 1,
            wgpu::BlendOperation::ReverseSubtract => 2,
            wgpu::BlendOperation::Min => 3,
            wgpu::BlendOperation::Max => 4,
        },
    );
}

fn push_color(bytes: &mut Vec<u8>, color: Option<ColorState>) {
    push_bool(bytes, color.is_some());
    let Some(ColorState { blend, write_mask }) = color else {
        return;
    };
    push_bool(bytes, blend.is_some());
    if let Some(wgpu::BlendState { color, alpha }) = blend {
        push_blend_component(bytes, color);
        push_blend_component(bytes, alpha);
    }
    push_u32(bytes, write_mask.bits());
}

fn push_raster(bytes: &mut Vec<u8>, raster: RasterState) {
    let RasterState {
        cull,
        front_face,
        alpha_to_coverage,
    } = raster;
    push_u8(
        bytes,
        match cull {
            None => 0,
            Some(wgpu::Face::Front) => 1,
            Some(wgpu::Face::Back) => 2,
        },
    );
    push_u8(
        bytes,
        match front_face {
            wgpu::FrontFace::Ccw => 0,
            wgpu::FrontFace::Cw => 1,
        },
    );
    push_bool(bytes, alpha_to_coverage);
}

fn push_depth(bytes: &mut Vec<u8>, depth: Option<DepthState>) {
    push_bool(bytes, depth.is_some());
    let Some(DepthState { test, write, bias }) = depth else {
        return;
    };
    push_compare_function(bytes, test);
    push_bool(bytes, write);
    let wgpu::DepthBiasState {
        constant,
        slope_scale,
        clamp,
    } = bias;
    push_u32(bytes, constant.cast_unsigned());
    push_f32(bytes, slope_scale);
    push_f32(bytes, clamp);
}

fn push_stencil_operation(bytes: &mut Vec<u8>, operation: wgpu::StencilOperation) {
    use wgpu::StencilOperation as S;
    push_u8(
        bytes,
        match operation {
            S::Keep => 0,
            S::Zero => 1,
            S::Replace => 2,
            S::Invert => 3,
            S::IncrementClamp => 4,
            S::DecrementClamp => 5,
            S::IncrementWrap => 6,
            S::DecrementWrap => 7,
        },
    );
}

fn push_stencil_face(bytes: &mut Vec<u8>, face: wgpu::StencilFaceState) {
    let wgpu::StencilFaceState {
        compare,
        fail_op,
        depth_fail_op,
        pass_op,
    } = face;
    push_compare_function(bytes, compare);
    push_stencil_operation(bytes, fail_op);
    push_stencil_operation(bytes, depth_fail_op);
    push_stencil_operation(bytes, pass_op);
}

fn push_stencil(bytes: &mut Vec<u8>, stencil: Option<StencilState>) {
    push_bool(bytes, stencil.is_some());
    let Some(StencilState { ops, reference }) = stencil else {
        return;
    };
    let wgpu::StencilState {
        front,
        back,
        read_mask,
        write_mask,
    } = ops;
    push_stencil_face(bytes, front);
    push_stencil_face(bytes, back);
    push_u32(bytes, read_mask);
    push_u32(bytes, write_mask);
    push_u32(bytes, reference);
}

fn push_render_state(bytes: &mut Vec<u8>, state: RenderState) {
    let RenderState {
        raster,
        depth,
        colors,
        stencil,
    } = state;
    push_raster(bytes, raster);
    push_depth(bytes, depth);
    push_u64(bytes, count(colors.len()));
    for color in colors {
        push_color(bytes, color);
    }
    push_stencil(bytes, stencil);
}

/// The pipeline state of every program `context` can build: its target signature, then its
/// render state for each key of `PipelineKey::ALL` in order.
pub(crate) fn pipeline_state_bytes(context: &Context) -> Vec<u8> {
    let mut bytes = Vec::new();
    let signature = context
        .signature()
        .expect("a stock context draws into attachments the runtime accepts");
    let colors: Vec<_> = signature.colors().collect();
    push_u64(&mut bytes, count(colors.len()));
    for format in colors {
        push_format(&mut bytes, format);
    }
    push_bool(&mut bytes, signature.depth().is_some());
    if let Some(format) = signature.depth() {
        push_format(&mut bytes, format);
    }
    push_u32(&mut bytes, signature.samples());
    for key in PipelineKey::ALL {
        push_render_state(&mut bytes, context.state(key));
    }
    bytes
}
