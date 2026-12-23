//! Samples a caller-owned game screen in an authored colour pass.
#[cfg(feature = "test-support")]
use std::sync::Arc;
use worldrunner_render_post::{
    AttachmentView, BuildContext, CopyOutput, CopySource, DrawContext, FeatureDeclaration,
    FeaturePass, FrameError, FrameFeature, PassEntry, PrepareContext, PreparedFeature, ResourceRef,
};

#[cfg(feature = "test-support")]
use super::game_screen_sampling::GameScreenSampling;

const SCREEN_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8UnormSrgb;

/// Samples one named, bottom-first, single-sample sRGB screen in an authored colour pass.
///
/// Register this feature on `FrameRenderer`, and include `screen` as an
/// `AttachmentView` in each frame plan. The view may be retained between frames.
/// Supply this feature in place of the stock scene draw at `entry`. The target pass
/// must have one colour attachment of `target_format`, one sample and no depth
/// attachment. Place later UI entries after `entry`.
pub struct GameScreenComposite {
    screen: ResourceRef,
    entry: PassEntry,
    target_format: wgpu::TextureFormat,
    #[cfg(feature = "test-support")]
    sampling: Arc<parking_lot::RwLock<GameScreenSampling>>,
}

impl GameScreenComposite {
    pub fn new(screen: ResourceRef, entry: PassEntry, target_format: wgpu::TextureFormat) -> Self {
        Self {
            screen,
            entry,
            target_format,
            #[cfg(feature = "test-support")]
            sampling: Arc::new(parking_lot::RwLock::new(GameScreenSampling::new())),
        }
    }

    #[cfg(feature = "test-support")]
    pub(super) fn sampling(&self) -> Arc<parking_lot::RwLock<GameScreenSampling>> {
        self.sampling.clone()
    }
}

impl FrameFeature for GameScreenComposite {
    fn declare(&self) -> FeatureDeclaration {
        let mut pass = FeaturePass::nth(self.entry.slot(), self.entry.occurrence());
        pass.reads.push(self.screen);
        pass.color_format = Some(self.target_format);
        pass.requires_no_depth = true;
        FeatureDeclaration {
            passes: vec![pass],
            effects: Vec::new(),
        }
    }

    fn build(&self, context: &BuildContext<'_>) -> Result<Box<dyn PreparedFeature>, FrameError> {
        let copy = CopyOutput::bottom_first(context.device, self.target_format);
        copy.validate_config(
            context.device,
            worldrunner_render_post::FrameConfig::new([1, 1], SCREEN_FORMAT, 1),
        )
        .map_err(|error| copy_error(&error))?;
        Ok(Box::new(PreparedScreen {
            screen: self.screen,
            copy,
            texture: None,
            source: None,
            #[cfg(feature = "test-support")]
            sampling: self.sampling.clone(),
        }))
    }
}

struct PreparedScreen {
    screen: ResourceRef,
    copy: CopyOutput,
    texture: Option<wgpu::Texture>,
    source: Option<CopySource>,
    #[cfg(feature = "test-support")]
    sampling: Arc<parking_lot::RwLock<GameScreenSampling>>,
}

const _: () = worldrunner_render_post::assert_send_sync::<PreparedScreen>();
impl PreparedFeature for PreparedScreen {
    fn prepare(&mut self, context: &mut PrepareContext<'_>) -> Result<(), FrameError> {
        let source = context.resource(self.screen)?;
        #[cfg(feature = "test-support")]
        if let Err(error) = validate_source(source) {
            self.sampling.write().preparation_failed();
            return Err(error);
        }
        #[cfg(not(feature = "test-support"))]
        validate_source(source)?;
        let texture = source.texture();
        let cached = self.texture.as_ref() == Some(texture);
        if !cached {
            let copy_source = match self.copy.source(context.device(), source) {
                Ok(source) => source,
                Err(error) => {
                    #[cfg(feature = "test-support")]
                    self.sampling.write().preparation_failed();
                    return Err(copy_error(&error));
                }
            };
            self.texture = Some(texture.clone());
            self.source = Some(copy_source);
        }
        #[cfg(feature = "test-support")]
        let bound = self.source.as_mut().expect("source built on cache miss");
        #[cfg(feature = "test-support")]
        self.sampling
            .read()
            .prepared(context, source, bound, cached);
        Ok(())
    }

    fn draw(
        &self,
        _: &DrawContext,
        pass: &mut wgpu::RenderPass<'_>,
    ) -> worldrunner_render_post::DrawRecord {
        self.source
            .as_ref()
            .expect("screen prepared before drawing")
            .record(pass);
        worldrunner_render_post::DrawRecord::none()
    }

    #[cfg(feature = "test-support")]
    fn draw_stock(
        &self,
        context: &DrawContext,
        draw: worldrunner_render_post::StockDraw<'_, '_, '_>,
    ) -> worldrunner_render_post::DrawRecord {
        let source = self
            .source
            .as_ref()
            .expect("screen prepared before drawing");
        if self.sampling.read().is_armed() {
            let sampling = self.sampling.clone();
            source.record_stock_observed(draw, move |event| {
                sampling.read().drawn(&event);
            });
            worldrunner_render_post::DrawRecord::none()
        } else {
            draw.draw_unobserved(self, context)
        }
    }
}

fn copy_error(error: &worldrunner_render_post::PostError) -> FrameError {
    FrameError::FeaturePreparation {
        feature: "game screen composite",
        reason: error.to_string(),
    }
}

fn validate_source(source: &AttachmentView) -> Result<(), FrameError> {
    if source.format() != SCREEN_FORMAT
        || source.texture().sample_count() != 1
        || !source
            .texture()
            .usage()
            .contains(wgpu::TextureUsages::TEXTURE_BINDING)
    {
        return Err(FrameError::FeaturePreparation {
            feature: "game screen composite",
            reason: format!(
                "screen {:?} must be a single-sample Rgba8UnormSrgb sampled attachment",
                source.resource()
            ),
        });
    }
    Ok(())
}
