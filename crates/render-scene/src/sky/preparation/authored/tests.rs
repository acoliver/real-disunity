use super::*;
use crate::device::GpuContext;

fn settings() -> EnvironmentPreparation {
    EnvironmentPreparation {
        convention: worldrunner_render_plan::SceneSpecularConvention::default(),
        cube_size: 8,
        mip_count: 4,
        specular_intensity_micro: 1_000_000,
        lut_size: 4,
        samples: 32,
        source_lod_tail: 1,
    }
}
fn cube() -> SceneSpecularCube {
    let mut bytes = vec![];
    for face in 0_u8..6 {
        for (mip, count) in [(0_u8, 64), (1, 16), (2, 16), (3, 16)] {
            bytes.extend(vec![face * 16 + mip; count]);
        }
    }
    SceneSpecularCube::new(8, bytes.into()).unwrap()
}
#[test]
fn authored_cube_budget_and_publication_fail_before_binding() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = GpuContext::shared_for_test().unwrap();
    let device = context.device();
    let cube = cube();
    let required = allocations(&cube, settings())
        .unwrap()
        .validate(&device.limits())
        .unwrap();
    let mut maps = None;
    let prepared = context
        .submission()
        .prepare(device, |encoder, _| {
            assert!(matches!(
                encode(
                    device,
                    context.submission().census(),
                    encoder,
                    &cube,
                    settings(),
                    AllocationBudget(required - 1)
                ),
                Err(PreparationError::Budget)
            ));
            maps = Some(encode(
                device,
                context.submission().census(),
                encoder,
                &cube,
                settings(),
                AllocationBudget(required),
            )?);
            Ok::<_, PreparationError>(())
        })
        .unwrap();
    assert!(maps.as_ref().unwrap().views().is_err());
    prepared.cancel();
    assert!(maps.unwrap().views().is_err());
    let mismatch = EnvironmentPreparation {
        mip_count: 3,
        ..settings()
    };
    assert!(allocations(&cube, mismatch).is_err());
}
#[test]
fn gpu_authored_cube_ignores_filtering_and_retains_every_face_and_mip_byte() {
    let _session = crate::test_support::SceneTestSession::acquire();
    assert_uploaded_cube(filtered_settings());
}

#[test]
fn gpu_authored_cube_retains_every_face_and_mip_byte() {
    let _session = crate::test_support::SceneTestSession::acquire();
    assert_uploaded_cube(settings());
}

fn assert_uploaded_cube(settings: EnvironmentPreparation) {
    let context = GpuContext::shared_for_test().unwrap();
    let device = context.device();
    let cube = cube();
    let buffer = device.create_buffer(&wgpu::BufferDescriptor {
        label: None,
        size: 24 * 512,
        usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
        mapped_at_creation: false,
    });
    let mut maps = None;
    let prepared = context
        .submission()
        .prepare(device, |encoder, _| {
            let environment = encode(
                device,
                context.submission().census(),
                encoder,
                &cube,
                settings,
                AllocationBudget(1_000_000),
            )?;
            for face in 0..6 {
                for mip in 0..4 {
                    let side = (8 >> mip).max(4);
                    encoder.copy_texture_to_buffer(
                        wgpu::TexelCopyTextureInfo {
                            texture: &environment.cube,
                            mip_level: mip,
                            origin: wgpu::Origin3d {
                                x: 0,
                                y: 0,
                                z: face,
                            },
                            aspect: wgpu::TextureAspect::All,
                        },
                        wgpu::TexelCopyBufferInfo {
                            buffer: &buffer,
                            layout: wgpu::TexelCopyBufferLayout {
                                offset: u64::from(face * 4 + mip) * 512,
                                bytes_per_row: Some(256),
                                rows_per_image: None,
                            },
                        },
                        wgpu::Extent3d {
                            width: side,
                            height: side,
                            depth_or_array_layers: 1,
                        },
                    );
                }
            }
            maps = Some(environment);
            Ok::<_, PreparationError>(())
        })
        .unwrap();
    prepared.submit().unwrap().index().unwrap();
    assert!(maps.unwrap().views().is_ok());
    let data = crate::sky::scene_tests::read(device, &buffer);
    assert_subresources(&data);
}
fn assert_subresources(data: &[u8]) {
    for face in 0_u8..6 {
        for mip in 0_u8..4 {
            let side = (8_u8 >> mip).max(4);
            for row in 0..side / 4 {
                let offset = usize::from(face * 4 + mip) * 512 + usize::from(row) * 256;
                assert_eq!(
                    &data[offset..offset + usize::from(side / 4) * 16],
                    vec![face * 16 + mip; usize::from(side / 4) * 16]
                );
            }
        }
    }
}

fn filtered_settings() -> EnvironmentPreparation {
    EnvironmentPreparation {
        samples: 128,
        source_lod_tail: 4,
        ..settings()
    }
}

#[test]
fn authored_maps_and_staging_are_counted_until_their_frame_completes() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = GpuContext::shared_for_test().unwrap();
    let census = context.submission().census().clone();
    let held = || {
        [
            "authored reflections",
            "integrated BRDF",
            "authored reflection staging",
        ]
        .map(|owner| crate::frame_hold::owned(&census, owner))
    };
    // Six BC6H faces of four mips at least one 4 by 4 block wide, the table, and the
    // row-aligned staging.
    let expected = [6 * (64 + 3 * 16), 4 * 4 * 8, 6 * (2 * 256 + 3 * 256)];
    let mut maps = None;
    let prepared = context
        .submission()
        .prepare(context.device(), |encoder, _| {
            maps = Some(encode(
                context.device(),
                context.submission().census(),
                encoder,
                &cube(),
                settings(),
                AllocationBudget(1_000_000),
            )?);
            Ok::<_, PreparationError>(())
        })
        .unwrap();
    assert_eq!(held(), expected, "recorded");
    prepared.submit().unwrap().index().unwrap();
    let in_flight = crate::frame_hold::while_in_flight(&context, || {
        drop(maps.take());
        held()
    });
    assert_eq!(in_flight, expected, "dropped with their frame in flight");
    assert_eq!(held(), [0, 0, 0]);
}
