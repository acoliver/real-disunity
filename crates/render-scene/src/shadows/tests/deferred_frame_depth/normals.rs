use super::super::deferred_gbuffer::{ALBEDO, read_rgba8, route};
use super::*;
use crate::compositor::{
    ColorOutput, DepthAccess, GameBuild, GameFeatureFactory, GamePassSpec, GamePasses, GameTargets,
    TargetDeclaration, TargetExtent,
};
use crate::frame::metadata::FrameProduct;
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};
use worldrunner_render_post::{
    BuildContext, DrawContext, DrawRecord, FeatureDeclaration, FrameError, FrameFeature,
    FrameState, GameFeatureId, GamePassId, PassDeclaration, PassEntry, PassSlot, PlanningViews,
    PrepareContext, PreparedFeature, ResourceRef,
};

const FEATURE: GameFeatureId = GameFeatureId::new("normals");
const PREPASS_DEPTH: GamePassId = GamePassId {
    feature: FEATURE,
    pass: "prepass-depth",
    index: 0,
};
const POST_GBUFFER_NORMALS: GamePassId = GamePassId {
    feature: FEATURE,
    pass: "post-gbuffer-normals",
    index: 0,
};

const SHADER: &str = "
@group(0) @binding(0) var albedo: texture_2d<f32>;
@vertex fn vs(@builtin(vertex_index) i: u32) -> @builtin(position) vec4<f32> {
    let p = array<vec2<f32>, 3>(vec2(-1.0,-1.0), vec2(3.0,-1.0), vec2(-1.0,3.0));
    return vec4<f32>(p[i], 0.5, 1.0);
}
@fragment fn fs(@builtin(position) position: vec4<f32>) -> @location(0) vec4<f32> {
    let pixel = textureLoad(albedo, vec2<i32>(position.xy), 0);
    if pixel.a == 0.0 { discard; }
    return vec4<f32>(0.0, 0.0, 1.0, 1.0);
}
";

#[derive(Clone, Copy)]
pub(super) enum Kind {
    Normals,
    /// `Normals`, and an ordinary pass after Opaque that attaches the route's albedo.
    NormalsThenSuffix,
    EarlyDepth,
}

impl Kind {
    fn writes_normals(self) -> bool {
        matches!(self, Self::Normals | Self::NormalsThenSuffix)
    }
}

struct SyntheticFactory {
    kind: Kind,
    draw: Arc<AtomicBool>,
    ssao_checked: Arc<AtomicBool>,
    split_expected: Arc<AtomicBool>,
}

impl GameFeatureFactory for SyntheticFactory {
    fn name(&self) -> &'static str {
        "frame depth synthetic writer"
    }
    fn targets(&self, _frame: &worldrunner_render_post::FrameConfig) -> Vec<TargetDeclaration> {
        vec![TargetDeclaration::new(
            "albedo",
            wgpu::TextureFormat::Rgba8Unorm,
            TargetExtent::Frame,
        )]
    }
    fn build(&self, context: &GameBuild<'_>) -> Result<Box<dyn FrameFeature>, FrameError> {
        Ok(Box::new(SyntheticFeature::new(
            context,
            self.kind,
            self.draw.clone(),
            self.ssao_checked.clone(),
            self.split_expected.clone(),
            false,
        )))
    }
    fn build_depth_prefix(
        &self,
        context: &GameBuild<'_>,
    ) -> Result<Option<Box<dyn FrameFeature>>, FrameError> {
        Ok(Some(Box::new(SyntheticFeature::new(
            context,
            self.kind,
            self.draw.clone(),
            self.ssao_checked.clone(),
            self.split_expected.clone(),
            true,
        ))))
    }
}

struct SyntheticFeature {
    targets: GameTargets,
    kind: Kind,
    draw: Arc<AtomicBool>,
    ssao_checked: Arc<AtomicBool>,
    split_expected: Arc<AtomicBool>,
    prefix: bool,
    pipeline: wgpu::RenderPipeline,
    bind_group: Option<wgpu::BindGroup>,
}

fn synthetic_pipeline(
    device: &wgpu::Device,
    kind: Kind,
    depth_format: wgpu::TextureFormat,
) -> wgpu::RenderPipeline {
    let (source, fragment, color, depth) = match kind {
        Kind::Normals | Kind::NormalsThenSuffix => (
            SHADER,
            Some("fs"),
            Some(wgpu::TextureFormat::Rgba16Float),
            None,
        ),
        Kind::EarlyDepth => (
            "@vertex fn vs(@builtin(vertex_index) i:u32)->@builtin(position) vec4<f32>{let p=array<vec2<f32>,3>(vec2(-1.0,-1.0),vec2(3.0,-1.0),vec2(-1.0,3.0));return vec4<f32>(p[i],0.01,1.0);}",
            None,
            None,
            Some(wgpu::DepthStencilState {
                format: depth_format,
                depth_write_enabled: Some(true),
                depth_compare: Some(wgpu::CompareFunction::LessEqual),
                stencil: wgpu::StencilState::default(),
                bias: wgpu::DepthBiasState::default(),
            }),
        ),
    };
    let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: Some("frame depth synthetic"),
        source: wgpu::ShaderSource::Wgsl(source.into()),
    });
    let targets = [color.map(Into::into)];
    device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: Some("frame depth synthetic"),
        layout: None,
        vertex: wgpu::VertexState {
            module: &module,
            entry_point: Some("vs"),
            compilation_options: wgpu::PipelineCompilationOptions::default(),
            buffers: &[],
        },
        fragment: fragment.map(|entry_point| wgpu::FragmentState {
            module: &module,
            entry_point: Some(entry_point),
            compilation_options: wgpu::PipelineCompilationOptions::default(),
            targets: &targets,
        }),
        primitive: wgpu::PrimitiveState::default(),
        depth_stencil: depth,
        multisample: wgpu::MultisampleState::default(),
        multiview_mask: None,
        cache: None,
    })
}

impl SyntheticFeature {
    fn new(
        context: &GameBuild<'_>,
        kind: Kind,
        draw: Arc<AtomicBool>,
        ssao_checked: Arc<AtomicBool>,
        split_expected: Arc<AtomicBool>,
        prefix: bool,
    ) -> Self {
        let pipeline = synthetic_pipeline(
            context.context.device(),
            kind,
            wgpu::TextureFormat::Depth32Float,
        );
        Self {
            targets: context.targets.clone(),
            kind,
            draw,
            ssao_checked,
            split_expected,
            prefix,
            pipeline,
            bind_group: None,
        }
    }

    fn specs(&self, has_prepass: bool) -> Vec<GamePassSpec> {
        if !self.prefix && matches!(self.kind, Kind::NormalsThenSuffix) {
            return vec![
                GamePassSpec::new(GamePassId {
                    feature: FEATURE,
                    pass: "suffix-albedo",
                    index: 0,
                })
                .at(FrameState::OverOpaque)
                .writing([ColorOutput::Target(ResourceRef::new("albedo"))]),
            ];
        }
        if !has_prepass || !self.prefix {
            return Vec::new();
        }
        let depth = GamePassSpec::new(PREPASS_DEPTH).with_depth(DepthAccess::ReadWrite);
        match self.kind {
            Kind::Normals | Kind::NormalsThenSuffix => vec![
                depth,
                GamePassSpec::new(POST_GBUFFER_NORMALS)
                    .over_stock_gbuffer()
                    .writing([ColorOutput::Prepass(FrameProduct::normals().resource())])
                    .reading([ResourceRef::new("albedo")]),
            ],
            Kind::EarlyDepth => vec![depth],
        }
    }
}

impl FrameFeature for SyntheticFeature {
    fn declare(&self) -> FeatureDeclaration {
        FeatureDeclaration {
            passes: Vec::new(),
            effects: Vec::new(),
        }
    }
    fn plan(
        &self,
        passes: &mut Vec<PassDeclaration>,
        views: &mut PlanningViews<'_>,
    ) -> Result<FeatureDeclaration, FrameError> {
        let mut declaration = self.declare();
        let has_prepass = passes
            .iter()
            .any(|pass| pass.slot == PassSlot::DepthNormalPrepass);
        for spec in self.specs(has_prepass) {
            declaration
                .passes
                .push(self.targets.plan_pass(&spec, passes, views)?);
        }
        Ok(declaration)
    }
    fn build(&self, _: &BuildContext<'_>) -> Result<Box<dyn PreparedFeature>, FrameError> {
        Ok(Box::new(Self {
            targets: self.targets.clone(),
            kind: self.kind,
            draw: self.draw.clone(),
            ssao_checked: self.ssao_checked.clone(),
            split_expected: self.split_expected.clone(),
            prefix: self.prefix,
            pipeline: self.pipeline.clone(),
            bind_group: None,
        }))
    }
}

impl SyntheticFeature {
    /// Checks what the full frame reports about the G-buffer, lighting and SSAO inputs.
    fn check_full_frame(&self, context: &PrepareContext<'_>) -> Result<(), FrameError> {
        for slot in [
            PassSlot::DeferredGbuffer,
            PassSlot::Game(PREPASS_DEPTH),
            PassSlot::Game(POST_GBUFFER_NORMALS),
        ] {
            assert_eq!(
                context.completed_in_prefix(PassEntry::new(slot)),
                self.split_expected.load(Ordering::SeqCst),
                "fitted split and whole frames must report completion correctly for {slot:?}"
            );
        }
        let gbuffer = context.pass(PassEntry::new(PassSlot::DeferredGbuffer))?;
        let lighting = context.pass(PassEntry::new(PassSlot::DeferredLighting))?;
        let g_depth = gbuffer
            .depth
            .as_ref()
            .ok_or(FrameError::AttachmentContract(PassEntry::new(
                PassSlot::DeferredGbuffer,
            )))?;
        let l_depth = lighting
            .depth
            .as_ref()
            .ok_or(FrameError::AttachmentContract(PassEntry::new(
                PassSlot::DeferredLighting,
            )))?;
        assert_eq!(
            context.resource(g_depth.resource)?.texture(),
            context.resource(l_depth.resource)?.texture(),
            "G-buffer and lighting must resolve to the same frame-depth texture"
        );
        let ssao_reads = context.sampled_reads(PassEntry::new(PassSlot::Ssao))?;
        assert!(
            ssao_reads
                .iter()
                .any(|read| read.resource() == FrameProduct::normals().resource()),
            "SSAO did not sample this frame's normals product"
        );
        let reads = context.sampled_reads(PassEntry::new(PassSlot::DeferredLighting))?;
        assert!(
            reads
                .iter()
                .any(|read| read.resource() == ResourceRef::new("albedo")),
            "lighting did not sample G-buffer albedo"
        );
        assert!(
            reads.iter().any(|read| read.resource() == g_depth.resource),
            "lighting did not sample frame depth"
        );
        self.ssao_checked.store(true, Ordering::SeqCst);
        Ok(())
    }
}

impl PreparedFeature for SyntheticFeature {
    fn prepare(&mut self, context: &mut PrepareContext<'_>) -> Result<(), FrameError> {
        if self.prefix && matches!(self.kind, Kind::EarlyDepth) {
            let entry = PassEntry::new(PassSlot::Game(PREPASS_DEPTH));
            let format = crate::compositor::PassTarget::of(context, entry)?
                .depth_format()
                .ok_or(FrameError::AttachmentContract(entry))?;
            self.pipeline = synthetic_pipeline(context.device(), self.kind, format);
        }
        if self.prefix && self.kind.writes_normals() {
            let input = context.resource(ResourceRef::new("albedo"))?.sampled_view();
            self.bind_group = Some(context.device().create_bind_group(
                &wgpu::BindGroupDescriptor {
                    label: Some("frame depth albedo"),
                    layout: &self.pipeline.get_bind_group_layout(0),
                    entries: &[wgpu::BindGroupEntry {
                        binding: 0,
                        resource: wgpu::BindingResource::TextureView(&input),
                    }],
                },
            ));
        }
        if !self.prefix && self.kind.writes_normals() {
            self.check_full_frame(context)?;
        }
        Ok(())
    }
    fn draw(&self, context: &DrawContext, pass: &mut wgpu::RenderPass<'_>) -> DrawRecord {
        if self.prefix
            && matches!(context.slot, PassSlot::Game(id) if id == PREPASS_DEPTH || id == POST_GBUFFER_NORMALS)
        {
            crate::scene_metadata::record_pass(context.slot);
        }
        let owns_draw = match self.kind {
            Kind::Normals | Kind::NormalsThenSuffix => {
                self.prefix && context.entry == PassEntry::new(PassSlot::Game(POST_GBUFFER_NORMALS))
            }
            Kind::EarlyDepth => {
                self.prefix && context.entry == PassEntry::new(PassSlot::Game(PREPASS_DEPTH))
            }
        };
        if owns_draw && self.draw.load(Ordering::SeqCst) {
            pass.set_pipeline(&self.pipeline);
            if let Some(bind_group) = &self.bind_group {
                pass.set_bind_group(0, bind_group, &[]);
            }
            pass.draw(0..3, 0..1);
        }
        DrawRecord::none()
    }
}

pub(super) struct SharedFrame {
    pub(super) scene: ShadowedScene,
    pub(super) frame: crate::compositor::FrameRenderer,
    pub(super) view: crate::SceneView,
    pub(super) split_expected: Arc<AtomicBool>,
}

impl SharedFrame {
    pub(super) fn draw(&mut self, context: &GpuContext) -> Result<(), ShadowError> {
        let color = self.frame.targets().scene().texture();
        let depth = self.frame.targets().depth().texture();
        let color = worldrunner_render_post::AttachmentView::new(
            worldrunner_render_post::ResourceRef::new("scene color"),
            color,
        )
        .unwrap();
        let depth = worldrunner_render_post::AttachmentView::new(
            worldrunner_render_post::ResourceRef::new("scene depth"),
            depth,
        )
        .unwrap();
        super::super::render_views(
            &mut self.scene,
            &mut self.frame,
            context,
            &self.view,
            crate::compositor::ColorDepth {
                color: &color,
                depth: &depth,
            },
        )
    }
}

pub(super) fn shared_frame(
    context: &GpuContext,
    members: super::super::deferred_depth_pixels::Members,
    kind: Kind,
    enabled: &Arc<AtomicBool>,
    checked: &Arc<AtomicBool>,
) -> SharedFrame {
    shared_frame_inner(context, members, kind, enabled, checked, true)
}

pub(super) fn shared_frame_without_writer(context: &GpuContext, kind: Kind) -> SharedFrame {
    shared_frame_inner(
        context,
        super::super::deferred_depth_pixels::Members::NO_CARD,
        kind,
        &Arc::new(AtomicBool::new(false)),
        &Arc::new(AtomicBool::new(false)),
        false,
    )
}

/// Installs the synthetic game with its `[draw, ssao_checked, split_expected]` flags.
pub(super) fn install(
    frame: &mut crate::compositor::FrameRenderer,
    context: &GpuContext,
    kind: Kind,
    [draw, ssao_checked, split_expected]: [&Arc<AtomicBool>; 3],
) {
    GamePasses::new()
        .with(Arc::new(SyntheticFactory {
            kind,
            draw: draw.clone(),
            ssao_checked: ssao_checked.clone(),
            split_expected: split_expected.clone(),
        }))
        .install(frame, context, None)
        .unwrap();
}

fn shared_frame_inner(
    context: &GpuContext,
    members: super::super::deferred_depth_pixels::Members,
    kind: Kind,
    enabled: &Arc<AtomicBool>,
    checked: &Arc<AtomicBool>,
    install_writer: bool,
) -> SharedFrame {
    let scene = super::super::deferred_depth_pixels::mixed_scene_at(members, [-457, 0, 2000]);
    let view = super::super::impostor::camera();
    let mut renderer = super::super::deferred_depth_pixels::make_renderer(context, &scene);
    renderer.set_depth_fitting(context, None).unwrap();
    let shared_route = if kind.writes_normals() {
        super::super::deferred_lighting::lit_route()
    } else {
        route()
    };
    renderer
        .scene_mut()
        .set_deferred_route(Some(shared_route.with_frame_depth()));
    let mut frame = crate::compositor::FrameRenderer::hdr(
        context,
        [view.viewport().width, view.viewport().height],
        crate::offscreen::OffscreenTarget::COLOR_FORMAT,
        1,
        worldrunner_render_post::ToneMap::Reinhard,
        scene.effects(),
    )
    .unwrap();
    renderer.scene_mut().register_deferred_route(&mut frame);
    let split_expected = Arc::new(AtomicBool::new(false));
    if install_writer {
        install(
            &mut frame,
            context,
            kind,
            [enabled, checked, &split_expected],
        );
    }
    SharedFrame {
        scene: renderer,
        frame,
        view,
        split_expected,
    }
}

pub(super) fn albedo(context: &GpuContext, frame: &mut SharedFrame) -> Vec<[u8; 4]> {
    let texture = frame.scene.scene_mut().gbuffer_texture(0).unwrap();
    read_rgba8(context, &texture)
}

pub(super) fn normals(context: &GpuContext, frame: &crate::compositor::FrameRenderer) -> Vec<u8> {
    let (_, normals) = frame.depth_statistics_source().unwrap().unwrap();
    super::super::shadowed_capture::read(context, normals.texture())
}

fn depth(context: &GpuContext, frame: &crate::compositor::FrameRenderer) -> Vec<f32> {
    super::super::deferred_route_depth::read_depth(context, &frame.ssao.as_ref().unwrap().depth)
}

#[test]
fn frame_depth_normals() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = super::super::context();
    let enabled = Arc::new(AtomicBool::new(true));
    let checked = Arc::new(AtomicBool::new(false));
    let mut no_card = shared_frame(
        &context,
        super::super::deferred_depth_pixels::Members::NO_CARD,
        Kind::Normals,
        &enabled,
        &checked,
    );
    let first = no_card.draw(&context);
    assert!(
        first.is_ok(),
        "frame-depth normals encoding must succeed: {first:?}"
    );
    assert!(
        checked.load(Ordering::SeqCst),
        "SSAO must sample frame normals"
    );
    let visible_albedo = albedo(&context, &mut no_card);
    let written_normals = normals(&context, &no_card.frame);
    enabled.store(false, Ordering::SeqCst);
    no_card.draw(&context).unwrap();
    let baseline = normals(&context, &no_card.frame);
    let mut alone = shared_frame(
        &context,
        super::super::deferred_depth_pixels::Members::ALONE,
        Kind::Normals,
        &enabled,
        &checked,
    );
    alone.draw(&context).unwrap();
    let alone_albedo = albedo(&context, &mut alone);
    let mut visible = 0;
    let mut occluded = 0;
    let mut changed = false;
    for (index, (&pixel, &alone_pixel)) in visible_albedo.iter().zip(&alone_albedo).enumerate() {
        let start = index * 8;
        let current = &written_normals[start..start + 8];
        let previous = &baseline[start..start + 8];
        if pixel == ALBEDO {
            assert_eq!(
                current,
                [0, 0, 0, 0, 0, 60, 0, 60],
                "visible normals must be +Z"
            );
            visible += 1;
            changed |= current != previous;
        }
        if alone_pixel == ALBEDO && pixel == [0; 4] {
            assert_eq!(current, previous, "occluded normals must preserve baseline");
            occluded += 1;
        }
    }
    assert!(visible > 0, "visible normals region pixel count is zero");
    assert!(occluded > 0, "occluded normals region pixel count is zero");
    assert!(changed, "visible normals draw changed no pixels");
}

#[test]
fn frame_depth_early_writer() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = super::super::context();
    let enabled = Arc::new(AtomicBool::new(true));
    let checked = Arc::new(AtomicBool::new(false));
    let mut alone = shared_frame(
        &context,
        super::super::deferred_depth_pixels::Members::ALONE,
        Kind::EarlyDepth,
        &enabled,
        &checked,
    );
    let first = alone.draw(&context);
    assert!(first.is_ok(), "early-writer frame must encode: {first:?}");
    let first_albedo = albedo(&context, &mut alone);
    let first_depth = depth(&context, &alone.frame);
    enabled.store(false, Ordering::SeqCst);
    alone.draw(&context).unwrap();
    let baseline_albedo = albedo(&context, &mut alone);
    let baseline_depth = depth(&context, &alone.frame);
    let known = baseline_albedo
        .iter()
        .filter(|&&pixel| pixel == ALBEDO)
        .count();
    assert!(known > 0, "known route pixel count is zero");
    for (index, &pixel) in baseline_albedo.iter().enumerate() {
        if pixel == ALBEDO {
            assert_eq!(
                first_albedo[index], [0; 4],
                "early writer must hide route albedo"
            );
            assert!(
                (first_depth[index] - 0.01).abs() <= 1e-6,
                "early writer depth must be 0.01"
            );
            assert!(
                (baseline_depth[index] - 0.01).abs() > 1e-6,
                "disabled writer must restore route depth"
            );
        }
    }
    enabled.store(true, Ordering::SeqCst);
    alone.draw(&context).unwrap();
    let third_albedo = albedo(&context, &mut alone);
    let third_depth = depth(&context, &alone.frame);
    for (index, &pixel) in baseline_albedo.iter().enumerate() {
        if pixel == ALBEDO {
            assert_eq!(
                third_albedo[index], [0; 4],
                "reenabled writer must hide route albedo"
            );
            assert!(
                (third_depth[index] - 0.01).abs() <= 1e-6,
                "reenabled writer depth must be 0.01"
            );
        }
    }
}
