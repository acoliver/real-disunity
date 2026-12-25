use std::sync::{Arc, Mutex};
use std::time::Duration;
use worldrunner_render_post::{
    BuildContext, DrawContext, FeatureDeclaration, FrameConfig, FrameError, FrameFeature,
    PrepareContext, PreparedFeature,
};
use worldrunner_render_scene::compositor::{
    FrameCameraHandle, GameBuild, GameFeatureFactory, GamePasses, TargetDeclaration, TargetExtent,
};

#[derive(Clone)]
pub(crate) struct CameraReader {
    pub(crate) camera: FrameCameraHandle,
    pub(crate) seen: Arc<Mutex<Vec<Duration>>>,
}

impl FrameFeature for CameraReader {
    fn declare(&self) -> FeatureDeclaration {
        FeatureDeclaration {
            passes: Vec::new(),
            effects: Vec::new(),
        }
    }

    fn build(&self, _: &BuildContext<'_>) -> Result<Box<dyn PreparedFeature>, FrameError> {
        Ok(Box::new(self.clone()))
    }
}

impl PreparedFeature for CameraReader {
    fn prepare(&mut self, _: &mut PrepareContext<'_>) -> Result<(), FrameError> {
        self.seen
            .lock()
            .unwrap()
            .push(self.camera.current()?.animation_time);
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

struct CameraFactory(Arc<Mutex<Vec<Duration>>>);

impl GameFeatureFactory for CameraFactory {
    fn name(&self) -> &'static str {
        "capture camera reader"
    }

    fn build(&self, context: &GameBuild<'_>) -> Result<Box<dyn FrameFeature>, FrameError> {
        Ok(Box::new(CameraReader {
            camera: context.camera.clone(),
            seen: self.0.clone(),
        }))
    }
}

pub(crate) fn camera_game(seen: &Arc<Mutex<Vec<Duration>>>) -> crate::GameRendering {
    crate::GameRendering {
        passes: GamePasses::new().with(Arc::new(CameraFactory(seen.clone()))),
        declared: None,
    }
}

#[derive(Default)]
pub(crate) struct ExtentProbe {
    declared: Mutex<Vec<FrameConfig>>,
    installed: Mutex<Vec<(FrameConfig, [u32; 2])>>,
}

impl ExtentProbe {
    pub(crate) fn game(self: &Arc<Self>) -> crate::GameRendering {
        crate::GameRendering {
            passes: GamePasses::new().with(self.clone()),
            declared: None,
        }
    }

    /// Checks the generations built since the last check, in order. One generation may ask for
    /// its declarations several times.
    pub(crate) fn check_generations(&self, expected: &[FrameConfig]) {
        let mut declared = std::mem::take(&mut *self.declared.lock().unwrap());
        declared.dedup();
        assert_eq!(declared, expected, "target declarations");
        let installed = std::mem::take(&mut *self.installed.lock().unwrap());
        let textures: Vec<_> = expected.iter().map(|frame| (*frame, frame.size)).collect();
        assert_eq!(installed, textures, "installed textures");
    }
}

impl GameFeatureFactory for ExtentProbe {
    fn name(&self) -> &'static str {
        "recipe target extent"
    }

    fn targets(&self, frame: &FrameConfig) -> Vec<TargetDeclaration> {
        self.declared.lock().unwrap().push(*frame);
        vec![TargetDeclaration::new(
            "recipe extent",
            wgpu::TextureFormat::Rgba8Unorm,
            TargetExtent::Fixed(frame.size),
        )]
    }

    fn build(&self, context: &GameBuild<'_>) -> Result<Box<dyn FrameFeature>, FrameError> {
        let texture = context.targets.texture("recipe extent")?;
        self.installed
            .lock()
            .unwrap()
            .push((context.frame, [texture.width(), texture.height()]));
        Ok(Box::new(crate::presentation::game_tests::Nothing))
    }
}
