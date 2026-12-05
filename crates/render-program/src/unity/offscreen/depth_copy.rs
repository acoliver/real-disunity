//! A whole-level depth conversion. Native texture copies require matching storage formats.

use std::sync::Arc;

use worldrunner_render_post::AttachmentLoad;
use worldrunner_render_post::contracts::{
    CheckedBindings, DepthAttachment, RasterId, RasterPass, ResourceUse, Semantic, TextureBinding,
    TextureBindingKind, TypedOperation, TypedWork, UseKind,
};

use crate::binding::{
    BindingAddress, BindingSource, ResourceBinding, ResourceKind, ResourceLayout,
};
use crate::error::ProgramError;
use crate::ids::TextureId;
use crate::module::{StageDeclarations, StageKind, StageModule, StageProgram, StageSource};
use crate::packet::TargetSignature;
use crate::state::{DepthState, RenderState};

use super::error::OffscreenError;
use super::finish::Finish;
use super::plan::Services;
use super::steps::Step;

const SHADER: &str = "
@group(0) @binding(0) var source: texture_depth_2d;
@vertex fn vs(@builtin(vertex_index) corner: u32) -> @builtin(position) vec4<f32> {
    let x = f32((corner << 1u) & 2u);
    let y = f32(corner & 2u);
    return vec4<f32>(x * 2.0 - 1.0, y * 2.0 - 1.0, 0.0, 1.0);
}
@fragment fn fs(@builtin(position) pixel: vec4<f32>) -> @builtin(frag_depth) f32 {
    return textureLoad(source, vec2<i32>(pixel.xy), 0);
}";

const KIND: wgpu::TextureSampleType = wgpu::TextureSampleType::Depth;
const DIMENSION: wgpu::TextureViewDimension = wgpu::TextureViewDimension::D2;
const VISIBILITY: wgpu::ShaderStages = wgpu::ShaderStages::FRAGMENT;

pub(super) struct DepthCopy {
    id: RasterId,
    source: TextureBinding,
    target: DepthAttachment,
}

pub(super) fn plan(
    svc: &mut Services<'_>,
    id: RasterId,
    (source, source_mip, source_element): (TextureId, u32, u32),
    (target, target_mip, target_element): (TextureId, u32, u32),
) -> Result<Step, OffscreenError> {
    let (from, _) = svc.import(source)?;
    let (to, _) = svc.import(target)?;
    let read = svc.tracker.cell(from.primary, source_mip, source_element);
    let source_view = svc.tracker.cell_view(
        from.primary,
        (source_mip, source_element),
        wgpu::TextureAspect::DepthOnly,
        read,
    )?;
    let (_, written) = svc.tracker.write(to.primary, target_mip, target_element);
    let target_view = svc.tracker.cell_view(
        to.primary,
        (target_mip, target_element),
        wgpu::TextureAspect::All,
        written,
    )?;
    Ok(Step::DepthCopy(Box::new(DepthCopy {
        id,
        source: TextureBinding {
            binding: 0,
            visibility: VISIBILITY,
            view: source_view,
            samples: 1,
            semantic: Semantic::Unspecified,
            kind: TextureBindingKind::Sampled(KIND),
        },
        target: DepthAttachment {
            view: target_view,
            before: None,
            load: AttachmentLoad::ClearDepth(0.0),
            store: wgpu::StoreOp::Store,
            read_only: false,
        },
    })))
}

impl Finish<'_> {
    pub(super) fn depth_copy(&mut self, copy: DepthCopy) -> Result<TypedOperation, OffscreenError> {
        let program = self
            .runtime
            .graphics_program(&stage(StageKind::Vertex)?, &stage(StageKind::Fragment)?)?;
        let device = self.runtime.device().clone();
        let bindings = vec![self.runtime.guarded(|| {
            CheckedBindings::build_with_resources(
                &device,
                &self.tracker.registry,
                std::slice::from_ref(&copy.source),
                &[],
                &[],
            )
        })??];
        let mut state = RenderState::fullscreen();
        state.colors.clear();
        state.depth = Some(DepthState {
            test: wgpu::CompareFunction::Always,
            write: true,
            bias: wgpu::DepthBiasState::default(),
        });
        let signature = TargetSignature::depth_attachment(copy.target.view.format(), 1)?;
        let pipeline = self.fullscreen_pipeline(&program, (&state, signature), &[], &bindings)?;
        let pass = RasterPass {
            id: copy.id,
            colors: Vec::new(),
            depth: Some(copy.target),
            uses: vec![ResourceUse::read(copy.source.view, UseKind::Sampled)],
            bindings,
        };
        Ok(TypedOperation::new(
            copy.id,
            TypedWork::Fullscreen {
                pass,
                pipeline,
                vertices: None,
            },
        ))
    }
}

fn stage(kind: StageKind) -> Result<StageProgram, ProgramError> {
    let (entry, declarations) = if kind == StageKind::Vertex {
        ("vs", StageDeclarations::default())
    } else {
        (
            "fs",
            StageDeclarations {
                resources: ResourceLayout::new(vec![ResourceBinding {
                    at: BindingAddress { set: 0, binding: 0 },
                    source: BindingSource::Unnamed,
                    visibility: VISIBILITY,
                    kind: ResourceKind::Texture {
                        dimension: DIMENSION,
                        sample: KIND,
                        multisampled: false,
                    },
                }]),
                constants: Vec::new(),
            },
        )
    };
    Ok(StageProgram::new(
        StageModule {
            source: StageSource::Wgsl(Arc::from(SHADER)),
            entry_point: entry.to_owned(),
            kind,
        },
        declarations,
    )?)
}
