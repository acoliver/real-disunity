//! A windowless session on a device made before it runs a caller's offscreen work in its frame.
use super::{Driver, host};
use crate::SharedGpu;
use crate::renderer::retained_tests::offscreen::{clearing_operations, is_cleared};
use worldrunner_render_gpu::device::DeviceRequirements;

#[test]
fn a_windowless_session_on_a_shared_device_runs_the_callers_offscreen_work_in_its_frame() {
    let mut gpu = SharedGpu::headless_for_test();
    let (device, authority) = gpu
        .device(&crate::tests::options(), &DeviceRequirements::default())
        .unwrap();
    let (operations, image, _runtime) = clearing_operations(&device, &authority);
    let mut driver = Driver::default();
    let mut host = host(crate::renderer::retained_tests::source());
    host.offer_program_entries(operations);
    let mut run = host.windowless(&mut driver, Some(gpu)).unwrap();

    let before = authority.submitted_serial();
    assert!(run.frame_settled().unwrap());
    assert_eq!(
        authority.submitted_serial(),
        before + 1,
        "the frame and the caller's work are one submission on the caller's authority"
    );
    run.shutdown().unwrap();

    assert!(
        is_cleared(&image.bytes(&device)),
        "the camera cleared the render texture in the session's frame"
    );
}

static PIXEL: [u8; 4] = [19, 37, 73, 255];
static MIPS: [worldrunner_render_gpu::texture::MipLevel<'static>; 1] =
    [worldrunner_render_gpu::texture::MipLevel {
        width: 1,
        height: 1,
        bytes_per_row: 4,
        rows: 1,
        bytes: &PIXEL,
    }];
static LAYER: worldrunner_render_gpu::texture::TextureLayer<'static> =
    worldrunner_render_gpu::texture::TextureLayer {
        format: wgpu::TextureFormat::Rgba8Unorm,
        width: 1,
        height: 1,
        mips: &MIPS,
    };

fn one_pixel_upload() -> worldrunner_render_gpu::texture::TextureUpload<'static> {
    worldrunner_render_gpu::texture::TextureUpload::new(
        &[LAYER],
        0,
        worldrunner_render_gpu::texture::TextureKind::D2,
    )
    .unwrap()
}

#[test]
fn shared_device_authority_accepts_an_explicit_cap_when_memory_is_unknown() {
    let mut gpu = SharedGpu::headless_for_test();
    let (device, authority) = gpu
        .device(&crate::tests::options(), &DeviceRequirements::default())
        .unwrap();
    let census = authority.census();
    census.set_device_local(0);
    assert_eq!(census.device_local(), None);
    assert_eq!(census.capacity(), None);

    let cap = 2_147_483_648;
    census.set_capacity(cap);
    let (cached_device, cached_authority) = gpu
        .device(&crate::tests::options(), &DeviceRequirements::default())
        .unwrap();
    assert_eq!(cached_device, device);
    assert!(cached_authority.same_authority(&authority));
    assert_eq!(cached_authority.census().capacity(), Some(cap));
}

#[test]
fn public_shared_device_upload_refuses_the_exact_shortfall_without_a_charge() {
    let mut gpu = SharedGpu::headless_for_test();
    let (device, authority) = gpu
        .device(&crate::tests::options(), &DeviceRequirements::default())
        .unwrap();
    let census = authority.census();
    census.set_device_local(0);
    census.set_capacity(3);

    let error = one_pixel_upload()
        .upload(
            &device,
            &authority,
            "shared host probe",
            wgpu::TextureUsages::empty(),
        )
        .unwrap_err();
    let worldrunner_render_gpu::texture::UploadError::Memory(refused) = error else {
        panic!("expected a memory refusal, got {error}");
    };
    assert_eq!(refused.owner, "shared host probe");
    assert_eq!(
        refused.class,
        worldrunner_render_gpu::census::ResourceClass::Texture
    );
    assert_eq!((refused.bytes, refused.free), (4, 3));
    assert!(refused.cause.is_none());
    assert_eq!(census.snapshot().total(), 0);
}

#[test]
fn public_shared_device_upload_fits_and_releases_its_capacity() {
    let mut gpu = SharedGpu::headless_for_test();
    let (device, authority) = gpu
        .device(&crate::tests::options(), &DeviceRequirements::default())
        .unwrap();
    let census = authority.census();
    census.set_device_local(0);
    census.set_capacity(4);

    let texture = one_pixel_upload()
        .upload(
            &device,
            &authority,
            "shared host probe",
            wgpu::TextureUsages::empty(),
        )
        .unwrap();
    assert_eq!(census.snapshot().total(), 4);
    drop(texture);
    assert_eq!(census.snapshot().total(), 0);
    assert_eq!(census.free(), Some(4));
}
