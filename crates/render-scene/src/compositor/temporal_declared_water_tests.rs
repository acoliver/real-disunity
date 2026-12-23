//! What a renderer whose game draws the water reports and accepts at the two renderer-level entries
//! that used to treat any installed water as drawn. The capture contract lists the writes the
//! frame's passes make, so water that no pass draws adds no snapshot or receiver writes unless
//! something else reads the snapshot banks. The geometry-only `encode` refuses water that the
//! stock passes draw and accepts water that they do not, as it accepts a scene without water.
use super::taa_end_to_end_tests::{OUTPUT, context};
use super::temporal_water_tests::{body, frame, scene_bytes};
use crate::compositor::{
    ConfiguredFrameRenderer, GamePasses, RendererConfiguration, StockReplacement, attachment,
    declaring_stock,
};
use crate::compositor::{FrameInput, PassPlan};
use crate::device::GpuContext;
use worldrunner_render_gpu::{
    configuration::AllocationBudget, submission::PrepareError, submission::capture::WriteKey,
};
use worldrunner_render_post::{
    AttachmentLoad, AttachmentView, BorrowedFeature, BuildContext, DrawContext, FeatureDeclaration,
    FrameConfig, FrameError, FrameFeature, PassDeclaration, PassSlot, PrepareContext,
    PreparedFeature, ResourceRef, ToneMap,
};

const EXTENT: [u32; 2] = [64, 64];
const REFUSAL: &str = "SSAO requires stock geometry composition";

/// An HDR renderer with, when `water`, one body, and the game inventory `game`.
fn settings(water: bool, game: GamePasses) -> RendererConfiguration {
    let mut settings = RendererConfiguration::new(EXTENT, OUTPUT, ToneMap::Reinhard);
    settings.frame = FrameConfig::new(EXTENT, wgpu::TextureFormat::Rgba16Float, 1);
    settings.game_passes = game;
    if water {
        settings.water = vec![body(false)];
    }
    settings
}

fn build(context: &GpuContext, settings: RendererConfiguration) -> ConfiguredFrameRenderer {
    ConfiguredFrameRenderer::new(context, settings, AllocationBudget(1 << 28)).unwrap()
}

/// The effect keys and the write keys of a capture of this renderer.
fn keys(
    context: &GpuContext,
    renderer: &mut ConfiguredFrameRenderer,
) -> (Vec<WriteKey>, Vec<WriteKey>) {
    let frame = renderer.renderer_mut();
    let effects = frame.capture_effect_keys(context.device()).unwrap();
    (effects, frame.capture_write_keys())
}

struct ReadsSnapshot;

struct Idle;

impl FrameFeature for ReadsSnapshot {
    fn declare(&self) -> FeatureDeclaration {
        let mut declaration = FeatureDeclaration::new(PassSlot::ScreenSpaceAfterTransparent);
        declaration.passes[0].reads = vec![ResourceRef::new("opaque snapshot color")];
        declaration
    }

    fn build(&self, _: &BuildContext<'_>) -> Result<Box<dyn PreparedFeature>, FrameError> {
        Ok(Box::new(Idle))
    }
}

impl PreparedFeature for Idle {
    fn prepare(&mut self, _: &mut PrepareContext<'_>) -> Result<(), FrameError> {
        Ok(())
    }

    fn draw(
        &self,
        _: &DrawContext,
        _: &mut wgpu::RenderPass<'_>,
    ) -> worldrunner_render_post::DrawRecord {
        worldrunner_render_post::DrawRecord::none()
    }
}

/// The declaration of a caller feature that reads the opaque colour snapshot after transparents.
fn reads_snapshot() -> FeatureDeclaration {
    ReadsSnapshot.declare()
}

#[test]
fn gpu_declared_water_lists_the_snapshot_banks_once_a_caller_feature_has_read_them() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = context();
    let device = context.device();
    let mut renderer = build(
        &context,
        settings(true, declaring_stock(StockReplacement::WATER)),
    );
    let (before, _) = keys(&context, &mut renderer);
    let (opaque, views) = opaque(&renderer);
    let mut output = opaque.clone();
    output.slot = PassSlot::ScreenSpaceAfterTransparent;
    for attachment in output.color.iter_mut().chain(&mut output.depth) {
        attachment.load = AttachmentLoad::Load;
    }
    let mut idle = Idle;
    let uniform = frame(EXTENT[0]);
    let mut encoder = context.submission().begin(device).unwrap();
    renderer
        .renderer_mut()
        .encode_frame(
            device,
            &mut encoder,
            PassPlan {
                passes: &[opaque, output],
                views: &views,
            },
            None,
            &mut [BorrowedFeature {
                declaration: reads_snapshot(),
                prepared: &mut idle,
            }],
            FrameInput {
                uniform,
                shadow: None,
            },
        )
        .unwrap();
    encoder.finish().submit().unwrap().index().unwrap();

    let (after, _) = keys(&context, &mut renderer);
    // The caller reads only the colour snapshot, so the frame allocates and writes that bank and
    // none of the depth copies nothing reads.
    assert_eq!(
        after.len(),
        before.len() + 1,
        "the one bank the caller read"
    );
}

/// The scene colour and depth of the renderer as one geometry-only opaque pass that clears the
/// colour to a visible grey.
fn opaque(renderer: &ConfiguredFrameRenderer) -> (PassDeclaration, [AttachmentView; 2]) {
    let targets = renderer.targets();
    let color =
        AttachmentView::new(ResourceRef::new("scene color"), targets.scene().texture()).unwrap();
    let depth =
        AttachmentView::new(ResourceRef::new("scene depth"), targets.depth().texture()).unwrap();
    let mut pass = PassDeclaration::new(PassSlot::Opaque);
    pass.color = Some(attachment(color.resource(), &color, false));
    pass.depth = Some(attachment(depth.resource(), &depth, true));
    if let Some(color) = &mut pass.color {
        color.load = AttachmentLoad::ClearColor(wgpu::Color {
            r: 0.25,
            g: 0.5,
            b: 0.75,
            a: 1.0,
        });
    }
    (pass, [color, depth])
}

/// One geometry-only frame through `FrameRenderer::encode`, and the scene colour it left.
fn encode(
    context: &GpuContext,
    renderer: &mut ConfiguredFrameRenderer,
) -> Result<Vec<u8>, FrameError> {
    let device = context.device();
    let (pass, views) = opaque(renderer);
    let frame = renderer.renderer_mut();
    let transaction = context
        .submission()
        .prepare(device, |encoder, _| {
            frame.encode(device, encoder, &[pass], &views, &mut [])
        })
        .map_err(|error| match error {
            PrepareError::Preparation(error) => error,
            other => panic!("the transaction did not start: {other:?}"),
        })?;
    transaction.submit().unwrap().index().unwrap();
    Ok(scene_bytes(context, renderer.renderer_mut()))
}

#[test]
fn gpu_declared_water_encodes_geometry_only_frames_like_a_scene_without_water() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = context();
    let control = encode(
        &context,
        &mut build(&context, settings(false, GamePasses::new())),
    )
    .expect("a scene without water encodes");
    let mut hidden = build(
        &context,
        settings(true, declaring_stock(StockReplacement::WATER)),
    );
    for frame in 0..2 {
        let output = encode(&context, &mut hidden)
            .unwrap_or_else(|error| panic!("frame {frame} refused: {error}"));
        assert!(
            output == control,
            "frame {frame} is the frame without water"
        );
    }
}

#[test]
fn gpu_stock_water_still_refuses_geometry_only_frames() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = context();
    let mut stock = build(&context, settings(true, GamePasses::new()));
    let error = encode(&context, &mut stock).expect_err("stock water needs stock composition");
    assert_eq!(error, FrameError::UnsupportedEffect(REFUSAL));
}
