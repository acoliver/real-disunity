use std::sync::Arc;
use worldrunner_render_post::{
    BuildContext, DrawContext, FeatureDeclaration, FrameError, FrameFeature, PassDeclaration,
    PassEntry, PassSlot, PlanningViews, PrepareContext, PreparedFeature,
};
use worldrunner_render_scene::wgpu;

#[derive(Clone, Default)]
pub(super) struct Refusal {
    armed: Arc<crossbeam_utils::atomic::AtomicCell<bool>>,
    preparations: Arc<crossbeam_utils::atomic::AtomicCell<u32>>,
}

impl Refusal {
    pub(super) fn set_refusing(&self, armed: bool) {
        self.armed.store(armed);
    }

    pub(super) fn preparations(&self) -> u32 {
        self.preparations.load()
    }

    pub(super) fn error() -> FrameError {
        FrameError::FeaturePreparation {
            feature: "public stock retry fixture",
            reason: "caller refused suffix preparation".into(),
        }
    }
}

impl FrameFeature for Refusal {
    fn declare(&self) -> FeatureDeclaration {
        FeatureDeclaration::new(PassSlot::Opaque)
    }

    fn plan(
        &self,
        passes: &mut Vec<PassDeclaration>,
        _: &mut PlanningViews<'_>,
    ) -> Result<FeatureDeclaration, FrameError> {
        let entry = PassEntry::new(PassSlot::Opaque);
        let opaque = passes
            .iter()
            .find(|pass| pass.entry() == entry)
            .ok_or(FrameError::AttachmentContract(entry))?;
        let mut declaration = self.declare();
        let pass = &mut declaration.passes[0];
        pass.color_format = opaque.color.as_ref().map(|color| color.format);
        pass.depth_format = opaque.depth.as_ref().map(|depth| depth.format);
        pass.additional_color_formats = opaque
            .additional_colors
            .iter()
            .map(|color| color.format)
            .collect();
        Ok(declaration)
    }

    fn build(&self, _: &BuildContext<'_>) -> Result<Box<dyn PreparedFeature>, FrameError> {
        Ok(Box::new(self.clone()))
    }
}

impl PreparedFeature for Refusal {
    fn prepare(&mut self, _: &mut PrepareContext<'_>) -> Result<(), FrameError> {
        self.preparations.store(self.preparations.load() + 1);
        if self.armed.load() {
            return Err(Self::error());
        }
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
