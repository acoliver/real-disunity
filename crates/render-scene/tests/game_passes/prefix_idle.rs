//! A zero-pass depth-prefix participant is prepared by the completed frame, not the prefix.
use super::shadowed::{capture_fit, shadowed};
use std::sync::{Arc, Mutex};
use worldrunner_render_post::{
    BuildContext, DrawContext, FeatureDeclaration, FrameError, FrameFeature, PassEntry, PassSlot,
    PrepareContext, PreparedFeature,
};
use worldrunner_render_scene::{
    compositor::{GameBuild, GameFeatureFactory, GamePasses},
    wgpu,
};

#[derive(Debug, Default, PartialEq, Eq)]
struct Seen {
    // The completing frame includes Opaque. The geometry prefix omits it.
    upload_in_complete_frame: Vec<bool>,
    ordinary_prepares: usize,
}

type PreparedAt = Arc<Mutex<Seen>>;

struct IdleFactory {
    prepared: PreparedAt,
}

impl GameFeatureFactory for IdleFactory {
    fn name(&self) -> &'static str {
        "zero-pass prefix participant"
    }

    fn build(&self, _context: &GameBuild<'_>) -> Result<Box<dyn FrameFeature>, FrameError> {
        Ok(Box::new(Idle {
            upload: None,
            prepared: self.prepared.clone(),
        }))
    }

    fn build_depth_prefix(
        &self,
        context: &GameBuild<'_>,
    ) -> Result<Option<Box<dyn FrameFeature>>, FrameError> {
        let buffer = context
            .context
            .device()
            .create_buffer(&wgpu::BufferDescriptor {
                label: Some("zero-pass prefix upload"),
                size: 4,
                usage: wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            });
        Ok(Some(Box::new(Idle {
            upload: Some(buffer),
            prepared: self.prepared.clone(),
        })))
    }
}

struct Idle {
    upload: Option<wgpu::Buffer>,
    prepared: PreparedAt,
}

impl FrameFeature for Idle {
    fn declare(&self) -> FeatureDeclaration {
        FeatureDeclaration {
            passes: Vec::new(),
            effects: Vec::new(),
        }
    }

    fn build(&self, _context: &BuildContext<'_>) -> Result<Box<dyn PreparedFeature>, FrameError> {
        Ok(Box::new(Self {
            upload: self.upload.clone(),
            prepared: self.prepared.clone(),
        }))
    }
}

impl PreparedFeature for Idle {
    fn prepare(&mut self, context: &mut PrepareContext<'_>) -> Result<(), FrameError> {
        if let Some(buffer) = &self.upload {
            let completing = context.pass(PassEntry::new(PassSlot::Opaque)).is_ok();
            context.upload_buffer(buffer, 0, &17_u32.to_le_bytes());
            self.prepared
                .lock()
                .unwrap()
                .upload_in_complete_frame
                .push(completing);
        } else {
            self.prepared.lock().unwrap().ordinary_prepares += 1;
        }
        Ok(())
    }

    fn draw(
        &self,
        _context: &DrawContext,
        _pass: &mut wgpu::RenderPass<'_>,
    ) -> worldrunner_render_post::DrawRecord {
        worldrunner_render_post::DrawRecord::none()
    }
}

#[test]
fn zero_pass_prefix_participant_is_prepared_once_by_frame_completion() {
    let _session = worldrunner_render_scene::test_support::SceneTestSession::acquire();
    let prepared = PreparedAt::default();
    let inventory = GamePasses::new().with(Arc::new(IdleFactory {
        prepared: prepared.clone(),
    }));
    let (mut rig, mut scene) = shadowed(inventory);

    let _fit = capture_fit(&mut rig, &mut scene, 0);

    assert_eq!(
        *prepared.lock().unwrap(),
        Seen {
            upload_in_complete_frame: vec![true],
            ordinary_prepares: 1,
        }
    );
}
