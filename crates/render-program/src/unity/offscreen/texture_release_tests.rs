use worldrunner_render_gpu::configuration::AllocationBudget;
use worldrunner_render_gpu::submission::SubmissionAuthority;

use crate::unity::offscreen::frame::{RenderDimension, RenderTextureSpec};

use super::{OffscreenError, TextureTable};
use crate::error::ProgramError;
use crate::ids::TextureId;
use crate::runtime::ProgramRuntime;

fn setup() -> (
    wgpu::Device,
    SubmissionAuthority,
    ProgramRuntime,
    TextureTable,
) {
    let (device, queue) = wgpu::Device::noop(&wgpu::DeviceDescriptor::default());
    let authority = SubmissionAuthority::new(queue);
    let runtime = ProgramRuntime::new(device.clone(), authority.clone(), AllocationBudget(64));
    (device, authority, runtime, TextureTable::default())
}

fn color_and_depth() -> RenderTextureSpec {
    RenderTextureSpec {
        id: TextureId(9081),
        size: [4, 4],
        dimension: RenderDimension::D2,
        graphics_format: 8,
        depth_bits: 24,
        depth_stencil_format: 0,
        mips: 1,
        srgb: false,
        generation: 0,
    }
}

fn assert_depth_over_budget(error: &OffscreenError) {
    assert!(
        matches!(
            error,
            OffscreenError::Program(ProgramError::OverBudget {
                required: 192,
                budget: 64,
            })
        ),
        "depth allocation should be refused after the color allocation: {error:?}"
    );
}

#[test]
fn busy_depth_refusal_retires_color_until_sync_can_release_it() {
    let (device, authority, mut runtime, mut textures) = setup();
    let initial = runtime.live_bytes();
    let frame = authority.begin(&device).expect("recording frame");

    assert_depth_over_budget(
        &textures
            .sync(&mut runtime, &[color_and_depth()])
            .unwrap_err(),
    );
    assert_eq!(runtime.live_bytes(), initial + 64);

    drop(frame);
    textures.sync(&mut runtime, &[]).unwrap();
    runtime.collect();
    assert_eq!(runtime.live_bytes(), initial);
}

#[test]
fn depth_refusal_without_recording_releases_color_immediately() {
    let (_device, _authority, mut runtime, mut textures) = setup();
    let initial = runtime.live_bytes();

    assert_depth_over_budget(
        &textures
            .sync(&mut runtime, &[color_and_depth()])
            .unwrap_err(),
    );
    runtime.collect();
    assert_eq!(runtime.live_bytes(), initial);
}
