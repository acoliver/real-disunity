use super::*;
use crate::{
    dynamic::{
        DynamicQuad,
        gpu_work::{GpuWork, measure},
    },
    renderer::{ScenePipelineOptions, ScenePipelines},
};
use worldrunner_render_gpu::submission::SubmissionAuthority;
use worldrunner_render_plan::{SceneTexture, TexelFormat, TextureColorSpace};
use worldrunner_world_simulation::graphics::RenderTextureId;

pub(super) struct Fixture {
    pub(super) device: wgpu::Device,
    pub(super) authority: SubmissionAuthority,
    pub(super) scene: SceneGpu,
}

impl Fixture {
    pub(super) fn new() -> Self {
        let (device, queue) = wgpu::Device::noop(&wgpu::DeviceDescriptor::default());
        let authority = SubmissionAuthority::new(queue);
        let pipelines = ScenePipelines::new(
            &device,
            ScenePipelineOptions::new(wgpu::TextureFormat::Rgba8UnormSrgb, 1),
        )
        .unwrap();
        let scene = SceneGpu::empty(&device, &authority, &pipelines).unwrap();
        Self {
            device,
            authority,
            scene,
        }
    }

    fn publish(&mut self, overlay: UiOverlay) -> GpuWork {
        measure(|| {
            self.scene
                .set_ui_overlay(&self.device, &self.authority, &Arc::new(overlay), &[])
                .unwrap();
        })
    }
}

pub(super) fn texel(red: u8) -> std::sync::Arc<SceneTexture> {
    std::sync::Arc::new(SceneTexture::Texels {
        format: TexelFormat::Rgba8Unorm,
        color_space: TextureColorSpace::Linear,
        width: 1,
        height: 1,
        mips: 1,
        bytes: vec![red, 0, 0, 255].into(),
    })
}

/// The image table every `plan()` draws from, so republished plans hold the same allocations as a
/// host does between updates.
static SHARED: std::sync::LazyLock<[std::sync::Arc<SceneTexture>; 2]> =
    std::sync::LazyLock::new(|| [texel(10), texel(20)]);

pub(super) fn plan() -> UiOverlay {
    UiOverlay {
        textures: SHARED.to_vec(),
        texture_indices: [
            (worldrunner_world_simulation::ui::UiTexture::Image(10), 0),
            (worldrunner_world_simulation::ui::UiTexture::Image(20), 1),
        ]
        .into(),
        streams: vec![],
        quads: (0..3)
            .map(|slot| DynamicQuad {
                texture: Some(slot),
                overlay: true,
                ..DynamicQuad::default()
            })
            .collect(),
        targets: vec![RenderTextureId::from_bits(5)],
        layer: None,
    }
}

#[test]
fn overlay_republish_identical_does_no_gpu_work() {
    let mut fixture = Fixture::new();
    let first = fixture.publish(plan());
    assert_eq!(first.texture_uploads, 3);
    assert!(first.buffer_creations > 0);
    assert_eq!(fixture.publish(plan()), GpuWork::default());
}

#[test]
fn overlay_republish_geometry_writes_only_the_changed_stream() {
    let mut fixture = Fixture::new();
    fixture.publish(plan());
    let mut changed = plan();
    changed.quads[1].rect[2] = 2.;
    assert_eq!(
        fixture.publish(changed),
        GpuWork {
            buffer_writes: 1,
            ..GpuWork::default()
        }
    );
}

#[test]
fn overlay_republish_texture_uploads_and_rebinds_only_the_changed_image() {
    let mut fixture = Fixture::new();
    fixture.publish(plan());
    let mut changed = plan();
    changed.textures[1] = texel(30);
    assert_eq!(
        fixture.publish(changed),
        GpuWork {
            texture_uploads: 1,
            material_bindings: 1,
            ..GpuWork::default()
        }
    );
}

#[test]
fn overlay_republish_rebinds_layers_without_uploading_the_stand_in() {
    let mut fixture = Fixture::new();
    let mut overlay = plan();
    overlay.layer = Some(1);
    fixture.publish(overlay);
    let atlas = crate::upload::placeholder_texture(&fixture.device, &fixture.authority).unwrap();
    for atlas in [Some(&*atlas), None] {
        let work = measure(|| {
            fixture
                .scene
                .bind_ui_layers(&fixture.device, &fixture.authority, atlas)
                .unwrap();
        });
        assert_eq!(
            work,
            GpuWork {
                material_bindings: 1,
                buffer_writes: 1,
                ..GpuWork::default()
            }
        );
    }
}
