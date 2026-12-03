use super::layout::{self, CopySpec, SourceSpec, Spec, StagedSpec};

#[derive(Clone, Copy)]
struct Observed {
    width: u32,
    height: u32,
    source_size: wgpu::Extent3d,
    dimension: wgpu::TextureDimension,
    format: wgpu::TextureFormat,
    mip_count: u32,
    layer_count: u32,
    sample_count: u32,
    source_usage: wgpu::TextureUsages,
    lanes: u32,
    columns: u32,
    stride: [u32; 2],
    aspect: wgpu::TextureAspect,
    mip: u32,
    origin: wgpu::Origin3d,
    offset: u64,
    extent: wgpu::Extent3d,
    bytes_per_row: Option<u32>,
    rows_per_image: Option<u32>,
    staging_size: u64,
    staging_usage: wgpu::BufferUsages,
    map_len: u64,
    request_cap: u64,
    device_limit: u64,
}

fn observed(width: u32, height: u32) -> Observed {
    let row = u64::from(width) * 4;
    let pitch = row.next_multiple_of(256);
    let bytes_per_row = u32::try_from(pitch).ok();
    let staging_size = pitch.checked_mul(u64::from(height)).unwrap_or(u64::MAX);
    Observed {
        width,
        height,
        source_size: wgpu::Extent3d {
            width,
            height,
            depth_or_array_layers: 1,
        },
        dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::Rgba8UnormSrgb,
        mip_count: 1,
        layer_count: 1,
        sample_count: 1,
        source_usage: wgpu::TextureUsages::RENDER_ATTACHMENT
            | wgpu::TextureUsages::TEXTURE_BINDING
            | wgpu::TextureUsages::COPY_SRC,
        lanes: 1,
        columns: 1,
        stride: [width, height],
        aspect: wgpu::TextureAspect::All,
        mip: 0,
        origin: wgpu::Origin3d::ZERO,
        offset: 0,
        extent: wgpu::Extent3d {
            width,
            height,
            depth_or_array_layers: 1,
        },
        bytes_per_row,
        rows_per_image: Some(height),
        staging_size,
        staging_usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST,
        map_len: staging_size,
        request_cap: 1 << 30,
        device_limit: 1 << 30,
    }
}

fn validate_observed(value: &Observed) -> Result<layout::Layout, layout::Error> {
    layout::validate(&Spec {
        expected_size: [value.width, value.height],
        source: SourceSpec {
            size: wgpu::Extent3d {
                depth_or_array_layers: value.layer_count,
                ..value.source_size
            },
            dimension: value.dimension,
            format: value.format,
            mip_count: value.mip_count,
            sample_count: value.sample_count,
            usage: value.source_usage,
        },
        copy: CopySpec {
            lanes: value.lanes,
            columns: value.columns,
            stride: value.stride,
            aspect: value.aspect,
            mip_level: value.mip,
            origin: value.origin,
            layout: wgpu::TexelCopyBufferLayout {
                offset: value.offset,
                bytes_per_row: value.bytes_per_row,
                rows_per_image: value.rows_per_image,
            },
            extent: value.extent,
        },
        staging: StagedSpec {
            size: value.staging_size,
            usage: value.staging_usage,
            map_len: value.map_len,
            request_cap: value.request_cap,
            device_limit: value.device_limit,
        },
    })
}

#[test]
fn computes_last_written_end_full_map_and_tight_length_independently() {
    for (width, height, end, map_len, tight) in [
        (13, 7, 1588, 1792, 364),
        (65, 64, 32516, 32768, 16640),
        (64, 64, 16384, 16384, 16384),
    ] {
        let result = validate_observed(&observed(width, height)).unwrap();
        let row = u64::from(width) * 4;
        let expected_end = result.pitch * u64::from(height - 1) + row;
        assert_eq!(expected_end, end);
        assert_eq!(result.map_len, map_len);
        assert_eq!(result.tight_len, tight);
        assert_eq!(row * u64::from(height), tight);
        assert_eq!(result.last_written_end, end);
    }
}

#[test]
fn rejects_each_observed_source_property_individually() {
    let base = observed(64, 64);
    let bad = [
        Observed {
            dimension: wgpu::TextureDimension::D3,
            ..base
        },
        Observed {
            format: wgpu::TextureFormat::Rgba8Unorm,
            ..base
        },
        Observed {
            mip_count: 2,
            ..base
        },
        Observed {
            layer_count: 2,
            ..base
        },
        Observed {
            sample_count: 4,
            ..base
        },
        Observed {
            source_usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
            ..base
        },
        Observed {
            source_size: wgpu::Extent3d {
                width: 63,
                ..base.source_size
            },
            ..base
        },
    ];
    for value in bad {
        assert!(
            validate_observed(&value).is_err(),
            "accepted bad source observation"
        );
    }
}

#[test]
fn rejects_each_observed_copy_property_individually() {
    let base = observed(64, 64);
    let bad = [
        Observed { lanes: 2, ..base },
        Observed { columns: 2, ..base },
        Observed {
            stride: [63, 64],
            ..base
        },
        Observed {
            aspect: wgpu::TextureAspect::DepthOnly,
            ..base
        },
        Observed { mip: 1, ..base },
        Observed {
            origin: wgpu::Origin3d { x: 1, y: 0, z: 0 },
            ..base
        },
        Observed { offset: 4, ..base },
        Observed {
            extent: wgpu::Extent3d {
                depth_or_array_layers: 2,
                ..base.extent
            },
            ..base
        },
        Observed {
            bytes_per_row: None,
            ..base
        },
        Observed {
            bytes_per_row: Some(512),
            ..base
        },
        Observed {
            rows_per_image: None,
            ..base
        },
        Observed {
            rows_per_image: Some(63),
            ..base
        },
    ];
    for value in bad {
        assert!(
            validate_observed(&value).is_err(),
            "accepted bad copy observation"
        );
    }
}

#[test]
fn validates_exact_staging_usage_size_map_and_independent_caps() {
    let base = observed(65, 64);
    for value in [
        Observed {
            staging_usage: wgpu::BufferUsages::COPY_DST,
            ..base
        },
        Observed {
            staging_size: 32516,
            ..base
        },
        Observed {
            map_len: 32516,
            ..base
        },
        Observed {
            request_cap: 32767,
            ..base
        },
        Observed {
            device_limit: 32767,
            ..base
        },
    ] {
        assert!(
            validate_observed(&value).is_err(),
            "accepted invalid staging observation"
        );
    }
    assert!(validate_observed(&base).is_ok());
}

#[test]
fn accepts_both_srgb_formats_and_rejects_unrepresentable_or_overhard_layouts() {
    let value = observed(13, 7);
    let bgra = Observed {
        format: wgpu::TextureFormat::Bgra8UnormSrgb,
        ..value
    };
    assert!(validate_observed(&bgra).is_ok());

    let unrepresentable_pitch = observed(1_073_741_824, 1);
    assert!(validate_observed(&unrepresentable_pitch).is_err());

    let overflow = observed(u32::MAX, u32::MAX);
    assert_eq!(validate_observed(&overflow), Err(layout::Error::Overflow));

    let over_hard_cap = observed(16_384, 16_385);
    assert!(
        validate_observed(&Observed {
            request_cap: u64::MAX,
            device_limit: u64::MAX,
            ..over_hard_cap
        })
        .is_err()
    );
}
