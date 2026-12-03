use super::*;

const SIZE: [u32; 2] = [64, 64];
const LIMITS: Limits = Limits {
    device_side: 1024,
    experiment_extent: [256, 128],
    device_bytes: 1 << 20,
    experiment_bytes: 1 << 18,
};

fn source([width, height]: [u32; 2]) -> Source {
    Source {
        size: wgpu::Extent3d {
            width,
            height,
            depth_or_array_layers: 1,
        },
        format: wgpu::TextureFormat::Rgba8UnormSrgb,
        dimension: wgpu::TextureDimension::D2,
        mips: 1,
        samples: 1,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
    }
}

#[test]
fn measures_tight_and_padded_rows_through_the_exact_last_payload_byte() {
    for (size, expected) in [
        ([64, 64], (256, 256, 16384, 16384)),
        ([65, 64], (260, 512, 32516, 32768)),
        ([13, 7], (52, 256, 1588, 1792)),
    ] {
        for format in [
            wgpu::TextureFormat::Rgba8UnormSrgb,
            wgpu::TextureFormat::Bgra8UnormSrgb,
        ] {
            let layout = Layout::checked(
                size,
                Source {
                    format,
                    ..source(size)
                },
                LIMITS,
            )
            .unwrap();
            assert_eq!(
                (layout.row, layout.pitch, layout.payload_end, layout.map_len),
                expected
            );
        }
    }
}

#[test]
fn rejects_nonexact_or_zero_extent_and_each_invalid_texture_property() {
    let valid = source(SIZE);
    for invalid in [
        source([64, 63]),
        Source {
            size: wgpu::Extent3d {
                depth_or_array_layers: 2,
                ..valid.size
            },
            ..valid
        },
        Source {
            dimension: wgpu::TextureDimension::D3,
            ..valid
        },
        Source { mips: 2, ..valid },
        Source {
            samples: 4,
            ..valid
        },
        Source {
            format: wgpu::TextureFormat::Rgba8Unorm,
            ..valid
        },
        Source {
            format: wgpu::TextureFormat::Rgba16Float,
            ..valid
        },
        Source {
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
            ..valid
        },
        Source {
            usage: wgpu::TextureUsages::COPY_SRC,
            ..valid
        },
    ] {
        assert_eq!(
            Layout::checked(SIZE, invalid, LIMITS),
            Err(LayoutError::Source)
        );
    }
    for zero in [[0, 64], [64, 0]] {
        assert_eq!(
            Layout::checked(zero, source(zero), LIMITS),
            Err(LayoutError::Extent)
        );
    }
}

#[test]
fn applies_device_and_experiment_caps_independently_to_extent_and_full_map() {
    for limits in [
        Limits {
            device_side: 63,
            ..LIMITS
        },
        Limits {
            experiment_extent: [63, 64],
            ..LIMITS
        },
        Limits {
            experiment_extent: [64, 63],
            ..LIMITS
        },
    ] {
        assert_eq!(
            Layout::checked(SIZE, source(SIZE), limits),
            Err(LayoutError::Extent)
        );
    }
    let size = [65, 64];
    for limits in [
        Limits {
            device_bytes: 32516,
            ..LIMITS
        },
        Limits {
            experiment_bytes: 32767,
            ..LIMITS
        },
    ] {
        assert_eq!(
            Layout::checked(size, source(size), limits),
            Err(LayoutError::Bytes)
        );
    }
    let exact = Limits {
        device_side: 65,
        experiment_extent: size,
        device_bytes: 32768,
        experiment_bytes: 32768,
    };
    assert_eq!(
        Layout::checked(size, source(size), exact).unwrap().map_len,
        32768
    );
}

#[test]
fn refuses_both_row_and_pitch_overflow() {
    let limits = Limits {
        device_side: u32::MAX,
        experiment_extent: [u32::MAX; 2],
        device_bytes: u64::MAX,
        experiment_bytes: u64::MAX,
    };
    for w in [u32::MAX, u32::MAX / 4] {
        let size = [w, 1];
        assert_eq!(
            Layout::checked(size, source(size), limits),
            Err(LayoutError::Bytes)
        );
    }
}
