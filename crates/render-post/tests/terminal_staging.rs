//! A terminal observation arms only the readback slot whose staging was claimed, and that claim
//! stays good when the slot is used again.
#![cfg(feature = "test-support")]

use worldrunner_render_gpu::device::DeviceRequirements;
use worldrunner_render_gpu::submission::{SubmissionAuthority, chronology};
use worldrunner_render_gpu::test_support::TestGpu;
use worldrunner_render_post::{FrameConfig, Readback, TerminalStagingClaim};

const SIZE: [u32; 2] = [4, 4];
const FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8UnormSrgb;
const REQUEST_BYTES: u64 = 1 << 20;

struct Rig {
    device: wgpu::Device,
    authority: SubmissionAuthority,
    source: wgpu::Texture,
}

impl Rig {
    fn new() -> Self {
        let gpu = TestGpu::shared(&DeviceRequirements::default()).unwrap();
        let source = gpu.device.create_texture(&wgpu::TextureDescriptor {
            label: Some("terminal source"),
            size: wgpu::Extent3d {
                width: SIZE[0],
                height: SIZE[1],
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: FORMAT,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT
                | wgpu::TextureUsages::TEXTURE_BINDING
                | wgpu::TextureUsages::COPY_SRC,
            view_formats: &[],
        });
        Self {
            authority: SubmissionAuthority::new(gpu.queue.clone()),
            device: gpu.device,
            source,
        }
    }

    fn slot(&self) -> Readback {
        Readback::new(
            &self.device,
            &worldrunner_render_gpu::census::MemoryCensus::new(),
            FrameConfig::new(SIZE, FORMAT, 1),
            1 << 20,
        )
        .unwrap()
    }

    fn clear(&self, encoder: &mut wgpu::CommandEncoder, color: wgpu::Color) {
        let view = self
            .source
            .create_view(&wgpu::TextureViewDescriptor::default());
        let _pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: &view,
                resolve_target: None,
                depth_slice: None,
                ops: wgpu::Operations {
                    load: wgpu::LoadOp::Clear(color),
                    store: wgpu::StoreOp::Store,
                },
            })],
            ..Default::default()
        });
    }

    /// Clears the source to `color`, arms `slot` with `claim`, copies the source into it and
    /// returns what the slot reads back.
    fn observed_copy(
        &self,
        slot: &mut Readback,
        claim: &TerminalStagingClaim,
        color: wgpu::Color,
    ) -> Vec<u8> {
        let mut observation = None;
        let limit = self.device.limits().max_buffer_size;
        let prepared = self
            .authority
            .prepare(&self.device, |encoder, publications| {
                self.clear(encoder, color);
                let armed = slot.arm_terminal_observation(
                    claim,
                    &self.source,
                    SIZE,
                    REQUEST_BYTES,
                    limit,
                    publications,
                );
                observation = Some(armed.map_err(|fault| format!("arm: {fault:?}"))?);
                chronology::record(&publications.clone(), encoder, 8, |encoder, _| {
                    slot.encode(encoder, &self.source)
                })
                .map(|_| ())
                .map_err(|error| format!("encode: {error:?}"))
            })
            .unwrap_or_else(|error| panic!("{error}"));
        slot.finish_terminal_observation(observation.expect("the slot was armed"))
            .unwrap_or_else(|fault| panic!("finish: {fault:?}"));
        let index = prepared.submit().unwrap().index().unwrap();
        slot.read_encoded(&self.device, Some(index)).unwrap()
    }
}

#[test]
fn another_slots_claim_of_the_same_size_is_refused_as_foreign() {
    let rig = Rig::new();
    let claimed = rig.slot();
    let other = rig.slot();
    let claim = claimed.claim_terminal_staging();
    let limit = rig.device.limits().max_buffer_size;
    rig.authority
        .prepare(&rig.device, |_, publications| {
            let armed = other.arm_terminal_observation(
                &claim,
                &rig.source,
                SIZE,
                REQUEST_BYTES,
                limit,
                publications,
            );
            let Err(fault) = armed else {
                panic!("another slot's claim armed this slot");
            };
            assert_eq!(format!("{fault:?}"), "Foreign");
            Ok::<(), std::convert::Infallible>(())
        })
        .unwrap()
        .cancel();
}

#[test]
fn a_slots_own_claim_arms_it_again_after_reuse_and_each_copy_reads_its_own_bytes() {
    let rig = Rig::new();
    let mut slot = rig.slot();
    let claim = slot.claim_terminal_staging();
    for (color, texel) in [
        (wgpu::Color::RED, [255_u8, 0, 0, 255]),
        (wgpu::Color::GREEN, [0, 255, 0, 255]),
    ] {
        let bytes = rig.observed_copy(&mut slot, &claim, color);
        assert_eq!(bytes, texel.repeat(16));
    }
}
