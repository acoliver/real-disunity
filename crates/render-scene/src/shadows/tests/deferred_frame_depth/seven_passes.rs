//! What a game's passes leave in the frame at each pass a game can draw, in a frame drawn whole
//! and in one that submits its depth prefix first.
//!
//! The passes fill one strip of the frame. Each starts a column further right than the one before
//! it, so a column shows the last pass that reached it, and swapping two neighbours changes one.
use super::normals::SharedFrame;
use super::*;
use crate::compositor::{
    ColorOutput, DepthAccess, GameBuild, GameFeatureFactory, GamePassSpec, GamePasses, GameTargets,
    PassTarget, plan_trace,
};
use crate::frame::metadata::FrameProduct;
use crate::scene_metadata::EXECUTED_PASSES;
use std::sync::Arc;
use worldrunner_render_post::{
    BuildContext, DrawContext, DrawRecord, FrameFeature, FrameState, GameFeatureId, GamePassId,
    PlanningViews, PrepareContext, PreparedFeature,
};

/// The game's passes in frame order. The first two belong to the depth prefix.
const FEATURE: GameFeatureId = GameFeatureId::new("strip");
const PASSES: [GamePassId; 7] = [
    GamePassId {
        feature: FEATURE,
        pass: "prepass-colour",
        index: 0,
    },
    GamePassId {
        feature: FEATURE,
        pass: "gbuffer-colour",
        index: 0,
    },
    GamePassId {
        feature: FEATURE,
        pass: "under-opaque",
        index: 0,
    },
    GamePassId {
        feature: FEATURE,
        pass: "over-opaque",
        index: 0,
    },
    GamePassId {
        feature: FEATURE,
        pass: "over-snapshots",
        index: 0,
    },
    GamePassId {
        feature: FEATURE,
        pass: "over-transparency",
        index: 0,
    },
    GamePassId {
        feature: FEATURE,
        pass: "final-colour",
        index: 0,
    },
];
const PREFIX_PASSES: usize = 2;

/// What each pass of [`PASSES`] writes. The prefix writes the normals product, with no coverage so
/// that shadow fitting ignores the strip. The rest write the frame's colour.
const VALUES: [[u8; 4]; 7] = [
    [0, 1, 0, 0],
    [0, 0, 1, 0],
    [1, 0, 0, 1],
    [0, 1, 0, 1],
    [0, 0, 1, 1],
    [1, 1, 0, 1],
    [0, 1, 1, 1],
];

const COLUMNS: u32 = 5;
const COLUMN: u32 = 16;
const LEFT: u32 = 16;
const TOP: u32 = 8;

/// 1.0 as a half float.
const ONE: u16 = 0x3c00;
/// The normals product in the middle of the strip's first two columns.
const NORMALS: [[u16; 4]; 2] = [[0, ONE, 0, 0], [0, 0, ONE, 0]];
/// The scene colour in the middle of each column.
const COLORS: [[u16; 4]; 5] = [
    [ONE, 0, 0, ONE],
    [0, ONE, 0, ONE],
    [0, 0, ONE, ONE],
    [ONE, ONE, 0, ONE],
    [0, ONE, ONE, ONE],
];

fn slot(index: usize) -> PassSlot {
    PassSlot::Game(PASSES[index])
}

/// The first column pass `index` fills; it fills every column after it too.
fn first_column(index: usize) -> u32 {
    let step = if index < PREFIX_PASSES {
        index
    } else {
        index - PREFIX_PASSES
    };
    u32::try_from(step).unwrap()
}

fn spec(index: usize) -> GamePassSpec {
    let spec = GamePassSpec::new(PASSES[index]);
    let spec = match index {
        0 => spec,
        1 => spec.over_stock_gbuffer(),
        2 => spec.at(FrameState::UnderOpaque),
        3 => spec.at(FrameState::OverOpaque),
        4 => spec.at(FrameState::OverSnapshots),
        5 => spec.at(FrameState::OverTransparency),
        _ => spec.at(FrameState::Final),
    };
    if index >= PREFIX_PASSES {
        return spec.writing([ColorOutput::Frame]);
    }
    let spec = spec.writing([ColorOutput::Prepass(FrameProduct::normals().resource())]);
    if index == 0 {
        // The nearest depth keeps the scene's own surfaces out of the strip.
        spec.with_depth(DepthAccess::ReadWrite)
    } else {
        spec
    }
}

struct StripFactory;

impl GameFeatureFactory for StripFactory {
    fn name(&self) -> &'static str {
        "seven passes"
    }

    fn build(&self, context: &GameBuild<'_>) -> Result<Box<dyn FrameFeature>, FrameError> {
        Ok(Box::new(StripFeature {
            targets: context.targets.clone(),
            prefix: false,
        }))
    }

    fn build_depth_prefix(
        &self,
        context: &GameBuild<'_>,
    ) -> Result<Option<Box<dyn FrameFeature>>, FrameError> {
        Ok(Some(Box::new(StripFeature {
            targets: context.targets.clone(),
            prefix: true,
        })))
    }
}

struct StripFeature {
    targets: GameTargets,
    prefix: bool,
}

impl StripFeature {
    fn passes(&self) -> std::ops::Range<usize> {
        if self.prefix {
            0..PREFIX_PASSES
        } else {
            PREFIX_PASSES..PASSES.len()
        }
    }
}

impl FrameFeature for StripFeature {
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
        for index in self.passes() {
            declaration
                .passes
                .push(self.targets.plan_pass(&spec(index), passes, views)?);
        }
        Ok(declaration)
    }

    fn build(&self, _: &BuildContext<'_>) -> Result<Box<dyn PreparedFeature>, FrameError> {
        Ok(Box::new(PreparedStrip {
            passes: self.passes(),
            pipelines: Vec::new(),
        }))
    }
}

struct PreparedStrip {
    passes: std::ops::Range<usize>,
    pipelines: Vec<(usize, wgpu::RenderPipeline)>,
}

impl PreparedFeature for PreparedStrip {
    fn prepare(&mut self, context: &mut PrepareContext<'_>) -> Result<(), FrameError> {
        self.pipelines.clear();
        for index in self.passes.clone() {
            let target = PassTarget::of(context, PassEntry::new(slot(index)))?;
            self.pipelines
                .push((index, pipeline(context.device(), &target, VALUES[index])));
        }
        Ok(())
    }

    fn draw(&self, context: &DrawContext, pass: &mut wgpu::RenderPass<'_>) -> DrawRecord {
        crate::scene_metadata::record_pass(context.slot);
        for (index, pipeline) in &self.pipelines {
            if slot(*index) == context.slot {
                let first = first_column(*index);
                pass.set_pipeline(pipeline);
                pass.set_scissor_rect(
                    LEFT + first * COLUMN,
                    TOP,
                    (COLUMNS - first) * COLUMN,
                    COLUMN,
                );
                pass.draw(0..3, 0..1);
            }
        }
        DrawRecord::none()
    }
}

/// Fills the scissor with `value` at depth 0.
fn pipeline(
    device: &wgpu::Device,
    target: &PassTarget,
    [r, g, b, a]: [u8; 4],
) -> wgpu::RenderPipeline {
    let source = format!(
        "@vertex fn vs(@builtin(vertex_index) i: u32) -> @builtin(position) vec4<f32> {{
    let p = array<vec2<f32>, 3>(vec2(-1.0, -1.0), vec2(3.0, -1.0), vec2(-1.0, 3.0));
    return vec4<f32>(p[i], 0.0, 1.0);
}}
@fragment fn fs() -> @location(0) vec4<f32> {{ return vec4<f32>({r}.0, {g}.0, {b}.0, {a}.0); }}"
    );
    let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: Some("seven passes"),
        source: wgpu::ShaderSource::Wgsl(source.into()),
    });
    let colors: Vec<_> = target
        .color_formats()
        .iter()
        .map(|&format| Some(format.into()))
        .collect();
    device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: Some("seven passes"),
        layout: None,
        vertex: wgpu::VertexState {
            module: &module,
            entry_point: Some("vs"),
            compilation_options: wgpu::PipelineCompilationOptions::default(),
            buffers: &[],
        },
        fragment: Some(wgpu::FragmentState {
            module: &module,
            entry_point: Some("fs"),
            compilation_options: wgpu::PipelineCompilationOptions::default(),
            targets: &colors,
        }),
        primitive: wgpu::PrimitiveState::default(),
        depth_stencil: target.depth_format().map(|format| wgpu::DepthStencilState {
            format,
            depth_write_enabled: Some(target.writes_depth()),
            depth_compare: Some(wgpu::CompareFunction::Always),
            stencil: wgpu::StencilState::default(),
            bias: wgpu::DepthBiasState::default(),
        }),
        multisample: wgpu::MultisampleState::default(),
        multiview_mask: None,
        cache: None,
    })
}

fn strip_frame(context: &GpuContext) -> SharedFrame {
    let mut frame =
        super::normals::shared_frame_without_writer(context, super::normals::Kind::Normals);
    GamePasses::new()
        .with(Arc::new(StripFactory))
        .install(&mut frame.frame, context, None)
        .unwrap();
    frame
}

/// The byte offset of the middle of `column` in a tightly packed image.
fn offset(texture: &wgpu::Texture, column: usize, texel: usize) -> usize {
    let x = LEFT + u32::try_from(column).unwrap() * COLUMN + COLUMN / 2;
    let y = TOP + COLUMN / 2;
    usize::try_from(y * texture.width() + x).unwrap() * texel
}

fn halves(texels: &[u8], at: usize) -> [u16; 4] {
    std::array::from_fn(|channel| {
        u16::from_le_bytes([texels[at + channel * 2], texels[at + channel * 2 + 1]])
    })
}

/// Compares the strip with the tables, and names every column that differs at once.
fn assert_strip(frame: &SharedFrame, context: &GpuContext) {
    let mut wrong = Vec::new();
    let mut check = |what: &str, column: usize, actual: [u16; 4], expected: [u16; 4]| {
        if actual != expected {
            wrong.push(format!(
                "{what} column {column}: {actual:04x?}, expected {expected:04x?}"
            ));
        }
    };
    let color_target = frame.frame.targets().texture();
    let color = super::super::shadowed_capture::read(context, color_target);
    for (column, expected) in COLORS.into_iter().enumerate() {
        let at = offset(color_target, column, 8);
        check("colour", column, halves(&color, at), expected);
    }
    let depth_target = &frame.frame.ssao.as_ref().expect("prepass metadata").depth;
    let normals = super::normals::normals(context, &frame.frame);
    for (column, expected) in NORMALS.into_iter().enumerate() {
        // The normals product has the prepass depth's extent.
        let at = offset(depth_target, column, 8);
        check("normals", column, halves(&normals, at), expected);
    }
    let depth =
        super::combined::read_aspect(context, depth_target, wgpu::TextureAspect::DepthOnly, 4);
    for column in 0..COLORS.len() {
        let at = offset(depth_target, column, 4);
        if depth[at..at + 4] != [0; 4] {
            wrong.push(format!(
                "depth column {column}: bytes {:02x?}, expected zero",
                &depth[at..at + 4]
            ));
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

/// Every game pass drew once, in the order of [`PASSES`], around the stock passes it is placed by.
fn assert_order() {
    let mut expected: Vec<_> = (0..PASSES.len()).map(slot).collect();
    expected.insert(3, PassSlot::Opaque);
    expected.insert(1, PassSlot::DeferredGbuffer);
    expected.insert(0, PassSlot::DepthNormalPrepass);
    let drawn: Vec<_> = EXECUTED_PASSES
        .with_borrow_mut(std::mem::take)
        .into_iter()
        .filter(|slot| expected.contains(slot))
        .collect();
    assert_eq!(drawn, expected);
}

/// The number of prefix plans and full plans submitted since the last call.
fn submitted() -> (usize, usize) {
    let plans = plan_trace::take();
    let prefixes = plans.iter().filter(|plan| plan.prefix).count();
    (prefixes, plans.len() - prefixes)
}

#[test]
fn seven_passes_keep_their_pixels_in_a_whole_frame() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = super::super::context();
    let mut frame = strip_frame(&context);
    let _ = plan_trace::take();
    EXECUTED_PASSES.with_borrow_mut(Vec::clear);
    frame.draw(&context).unwrap();
    assert_eq!(submitted(), (0, 1), "the frame must be drawn whole");
    assert_order();
    assert_strip(&frame, &context);
}

#[test]
fn seven_passes_keep_their_pixels_in_a_split_frame() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = super::super::context();
    let mut frame = strip_frame(&context);
    frame
        .scene
        .set_depth_fitting(&context, Some(super::prefix::fitted_settings()))
        .unwrap();
    super::prefix::fitted_draw(&mut frame, &context, false).unwrap();
    assert_eq!(submitted(), (1, 1), "the prefix must be submitted first");
    assert_order();
    assert_strip(&frame, &context);
}

#[test]
fn a_repeated_whole_frame_reuses_its_pass_order() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = super::super::context();
    let mut frame = strip_frame(&context);
    // The first frame draws the shadow maps and the second keeps them, so their passes differ.
    frame.draw(&context).unwrap();
    frame.draw(&context).unwrap();
    let computed = frame.frame.computed_orders();
    assert!(computed > 0, "the first frames must ask the graph");
    EXECUTED_PASSES.with_borrow_mut(Vec::clear);
    frame.draw(&context).unwrap();
    assert_eq!(frame.frame.computed_orders(), computed);
    assert_order();
    assert_strip(&frame, &context);
}

#[test]
fn a_repeated_split_frame_reuses_both_pass_orders() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = super::super::context();
    let mut frame = strip_frame(&context);
    frame
        .scene
        .set_depth_fitting(&context, Some(super::prefix::fitted_settings()))
        .unwrap();
    // The first frame draws the shadow maps and the second keeps them, so their passes differ.
    super::prefix::fitted_draw(&mut frame, &context, false).unwrap();
    super::prefix::fitted_draw(&mut frame, &context, false).unwrap();
    let computed = frame.frame.computed_orders();
    assert!(
        computed > 1,
        "the prefix and the frame must each ask the graph"
    );
    super::prefix::fitted_draw(&mut frame, &context, false).unwrap();
    assert_eq!(submitted(), (1, 1), "the repeated frame must be split too");
    assert_eq!(frame.frame.computed_orders(), computed);
    assert_order();
    assert_strip(&frame, &context);
}
