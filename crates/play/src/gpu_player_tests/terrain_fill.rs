use super::*;
use crate::offscreen::tests::kernels::{
    code,
    compute_bytes::{Binding, Kernel, Variant},
    shader_bytes, write_compute,
};

fn fixture(directory: &Path) -> std::path::PathBuf {
    let mut variant = Variant::new(
        &code(
            r"
@group(0) @binding(0) var source: texture_2d_array<f32>;
@group(0) @binding(1) var out: texture_storage_2d<rgba8unorm, write>;
@compute @workgroup_size(8, 8, 1)
fn main(@builtin(global_invocation_id) id: vec3<u32>) {
    let packed = vec2<i32>(id.xy);
    let texel = vec2<i32>(packed.x % 8, packed.y);
    textureStore(out, packed, textureLoad(source, texel, packed.x / 8, 0));
}",
        ),
        [8, 8, 1],
    );
    variant.textures = vec![Binding::texture("_Source", 0, None, 5)];
    variant.writable = vec![Binding::image("_Out", 1, 2)];
    write_compute(
        directory,
        "terrain-fill.assets",
        vec![(
            1,
            shader_bytes("PackSlices", vec![Kernel::single("Pack", variant)]),
        )],
    );
    let request = directory.join("terrain-fill.fixture");
    std::fs::write(&request, "portable-terrain-fill-v1\n").unwrap();
    request
}

#[test]
fn explicit_camera_burst_reads_every_array_slice_in_order() {
    let _turn = fixture_turn();
    let stage = tempfile::tempdir().unwrap();
    let request = fixture(stage.path());
    let gpu = PlayerGpu::headless(stage.path(), &GpuLaunch::default()).unwrap();
    let mut host = booted_fixture_host();
    gpu.install(&mut host, false).unwrap();
    let profile = crate::update_timing::Profile::frame_profile(0).unwrap();
    let result = host.run_slice(&request);
    let (rows, dropped) = profile.finish();
    let report = gpu.report();
    assert!(result.is_ok(), "{result:?}; {report:?}");
    assert!(report.errors.is_empty(), "{:?}", report.errors);
    assert!(report.failures.is_empty(), "{:?}", report.failures);
    assert_eq!(report.flushes, 9);
    assert_eq!(report.pixel_reads, 9);
    assert_eq!(dropped, 0);
    let mut scans = rows
        .iter()
        .filter(|row| row.stage == "target_reference_checks");
    let counts: Vec<usize> = scans
        .next()
        .and_then(|row| row.detail.as_deref())
        .unwrap()
        .split_whitespace()
        .map(|count| count.parse().unwrap())
        .collect();
    assert_eq!(scans.count(), 8, "one adapter pass at each following read");
    assert!(counts[0] >= 32, "the camera burst must reach the adapter");
    assert_eq!(
        counts[1], counts[0],
        "one target reference inspection per record"
    );
    let staged: Vec<u64> = rows
        .iter()
        .filter(|row| row.stage == "pixel_read_staging_bytes")
        .map(|row| row.detail.as_deref().unwrap().parse().unwrap())
        .collect();
    let alignment = u64::from(wgpu::COPY_BYTES_PER_ROW_ALIGNMENT);
    assert_eq!(staged.len(), 9);
    assert_eq!(
        staged[0],
        256 * 4 * 8,
        "the first read covers all packed slices"
    );
    assert_eq!(
        staged[1..],
        [alignment * 2; 8],
        "each follow-up stages only two requested rows"
    );
}
