use super::targets::{FrameEffect, SubresourceWrite};
use super::{GameTargets, TargetDeclaration, TargetExtent, TargetStore};
use crate::device::GpuContext;
use std::sync::Arc;
use worldrunner_render_gpu::submission::{
    Publications,
    capture::{CaptureError, CaptureWrites},
};
use worldrunner_render_post::FrameError;

pub(super) const KEPT: &str = "frame start kept";

pub(super) fn kept_target() -> TargetDeclaration {
    TargetDeclaration::new(
        KEPT,
        wgpu::TextureFormat::Rgba8Unorm,
        TargetExtent::Fixed([4, 4]),
    )
    .layers(2)
    .persistent()
}

pub(super) fn source_target() -> TargetDeclaration {
    TargetDeclaration::new(
        "page source",
        wgpu::TextureFormat::Rgba8Unorm,
        TargetExtent::Fixed([4, 4]),
    )
    .persistent()
}

pub(super) struct Rig {
    pub(super) context: GpuContext,
    pub(super) store: Arc<TargetStore>,
    pub(super) targets: GameTargets,
}

impl Rig {
    pub(super) fn new(declarations: &[TargetDeclaration]) -> Self {
        let context = GpuContext::shared_for_test().unwrap();
        let store = Arc::new(TargetStore::build(
            context.device(),
            None,
            declarations,
            [8, 8],
        ));
        let targets = GameTargets::new(store.clone());
        Self {
            context,
            store,
            targets,
        }
    }

    pub(super) fn stage_layer_zero(&self, frame: &mut Publications) {
        FrameEffect {
            backing: self.store.backing(KEPT).unwrap().clone(),
            written: vec![SubresourceWrite {
                layer: 0,
                mip: 0,
                stored: true,
            }],
        }
        .stage(frame);
    }

    pub(super) fn stage_write(&self, frame: &mut Publications, write: super::PageWrite) {
        let backing = self.store.backing(write.target).unwrap().clone();
        FrameEffect {
            backing,
            written: vec![SubresourceWrite {
                layer: write.layer,
                mip: write.mip,
                stored: true,
            }],
        }
        .stage(frame);
    }

    pub(super) fn transaction(&self, plan: impl FnOnce(&GameTargets)) {
        self.context
            .submission()
            .prepare(self.context.device(), |_, _| {
                plan(&self.targets);
                Ok::<_, FrameError>(())
            })
            .unwrap()
            .submit()
            .unwrap()
            .index()
            .unwrap();
        self.settle();
    }

    pub(super) fn settle(&self) {
        self.context.submission().wait_submitted().unwrap();
        self.context
            .device()
            .poll(wgpu::PollType::wait_indefinitely())
            .unwrap();
    }

    pub(super) fn capture(
        &self,
        prefix: impl FnOnce(&GameTargets, &mut Publications),
        suffix: impl FnOnce(&GameTargets, &mut Publications) -> Result<(), FrameError>,
    ) -> Result<(), FrameError> {
        self.capture_target(
            KEPT,
            |targets, _, frame| prefix(targets, frame),
            |targets, _, frame| suffix(targets, frame),
        )
    }

    pub(super) fn capture_target(
        &self,
        name: &str,
        prefix: impl FnOnce(&GameTargets, &mut wgpu::CommandEncoder, &mut Publications),
        suffix: impl FnOnce(
            &GameTargets,
            &mut wgpu::CommandEncoder,
            &mut Publications,
        ) -> Result<(), FrameError>,
    ) -> Result<(), FrameError> {
        let key = self.store.backing(name).unwrap().write_key();
        let keys = [key];
        let writes = CaptureWrites::new(keys, keys, keys).unwrap();
        let device = self.context.device();
        let first = self
            .context
            .submission()
            .begin_capture(device, writes, (), |encoder, frame, ()| {
                prefix(&self.targets, encoder, frame);
                Ok::<_, FrameError>(())
            })
            .unwrap();
        match first.submit().unwrap().resume(
            device,
            |_, _| Ok::<_, FrameError>(()),
            |encoder, frame, (), ()| suffix(&self.targets, encoder, frame),
        ) {
            Ok(second) => {
                second
                    .submit()
                    .unwrap()
                    .finish(device, |_, _| Ok::<_, FrameError>(()))
                    .unwrap();
                self.settle();
                Ok(())
            }
            Err(CaptureError::Preparation(error)) => Err(error),
            Err(error) => panic!("the capture failed outside the suffix: {error:?}"),
        }
    }
}
