use super::*;
use worldrunner_render_gpu::submission::capture::{
    CaptureError, CaptureObserver, CaptureWrites, WriteKey,
};
use worldrunner_render_scene::compositor::StockDepthPrefix;

impl Frame {
    /// The write contract of a capture whose prefix is the stock depth prefix and whose suffix
    /// is the stock scene with the caller's pass.
    fn capture_writes(&mut self, prefix: &StockDepthPrefix) -> CaptureWrites {
        let device = self.context.device();
        let scene_keys = self.gpu.capture_write_keys(device).unwrap();
        let plan = prefix.plan();
        let written: Vec<&wgpu::Texture> = plan.views.iter().map(AttachmentView::texture).collect();
        let metadata = self.renderer.capture_texture_keys(&written).unwrap();
        let mut suffix = scene_keys.clone();
        suffix.push(self.gpu.instance_history_key());
        suffix.extend(self.renderer.capture_write_keys());
        suffix.extend(
            self.renderer
                .capture_effect_keys_for_scene(device, &self.gpu)
                .unwrap(),
        );
        suffix.extend(
            self.renderer
                .capture_texture_keys(&[self.color.texture(), self.depth.texture(), &self.caller])
                .unwrap(),
        );
        let scene_depth = self
            .renderer
            .capture_texture_keys(&[self.depth.texture()])
            .unwrap()[0];
        // The suffix reuses what the prefix completed, except the depth the opaque pass loads.
        suffix.retain(|key| *key == scene_depth || !metadata.contains(key));
        let mut first = scene_keys;
        first.extend(metadata);
        let owned: Vec<WriteKey> = first
            .iter()
            .copied()
            .filter(|key| suffix.contains(key))
            .collect();
        CaptureWrites::new(first, suffix, owned).unwrap()
    }

    /// One frame as a same-frame capture: the prefix submits alone, then the suffix is prepared
    /// and submitted. Returns the suffix's refusal, with the capture's observer.
    pub(super) fn capture_composed(
        &mut self,
        view: &SceneView,
        sampler: &mut Sampler,
    ) -> (Result<(), FrameError>, CaptureObserver) {
        let device = self.context.device().clone();
        let authority = self.context.submission().clone();
        let uniform = self.uniform(view);
        let prefix = self
            .renderer
            .stock_depth_prefix(
                &device,
                PrefixScene {
                    gpu: &mut self.gpu,
                    pipelines: &self.pipelines,
                },
            )
            .unwrap();
        let writes = self.capture_writes(&prefix);
        let first = authority
            .begin_capture(&device, writes, (), |encoder, _, ()| {
                prefix.encode(
                    &mut self.renderer,
                    &device,
                    encoder,
                    PrefixScene {
                        gpu: &mut self.gpu,
                        pipelines: &self.pipelines,
                    },
                    uniform,
                    PrefixContribution {
                        plan: &empty_plan(),
                        features: &mut [],
                    },
                )
            })
            .unwrap_or_else(|error| panic!("prefix was not prepared: {error:?}"));
        let continuation = first.submit().unwrap();
        let observer = continuation.observer();
        let resumed = continuation.resume(
            &device,
            |_, _| Ok::<_, FrameError>(()),
            |encoder, _, (), ()| self.encode_suffix(encoder, &uniform, sampler),
        );
        let outcome = match resumed {
            Ok(suffix) => {
                suffix
                    .submit()
                    .unwrap()
                    .finish(&device, |_, _| Ok::<_, FrameError>(()))
                    .unwrap();
                Ok(())
            }
            Err(CaptureError::Preparation(error)) => Err(error),
            Err(other) => panic!("unexpected capture failure: {other:?}"),
        };
        (outcome, observer)
    }

    /// The texture behind the prefix plan's prepass depth attachment: the original device depth.
    pub(super) fn prepass_depth_texture(&mut self) -> wgpu::Texture {
        let prefix = self
            .renderer
            .stock_depth_prefix(
                self.context.device(),
                PrefixScene {
                    gpu: &mut self.gpu,
                    pipelines: &self.pipelines,
                },
            )
            .unwrap();
        let plan = prefix.plan();
        let resource = prepass_depth_of(&plan);
        plan.views
            .iter()
            .find(|view| view.resource() == resource)
            .expect("the prefix attaches its prepass depth")
            .texture()
            .clone()
    }
}
