use super::*;

#[test]
fn readback_preflight_rejects_row_overflow_and_disabled_usage() {
    let limits = wgpu::Limits {
        max_texture_dimension_2d: u32::MAX,
        max_buffer_size: u64::MAX,
        ..wgpu::Limits::default()
    };
    let mut desc = descriptor(1, ReceiverDimension::D2);
    for resolution in [u32::MAX / 4, u32::MAX / 4 + 1] {
        desc.resolution = resolution;
        assert_eq!(desc.validate(&limits), Ok(()));
        assert_eq!(
            desc.validate_readback(&limits),
            Err(DepthMapError::SizeOverflow)
        );
    }
    desc.readback = false;
    assert_eq!(
        desc.validate_readback(&limits),
        Err(DepthMapError::ReadbackDisabled)
    );
}

#[test]
fn readback_respects_the_device_buffer_limit() {
    let desc = descriptor(1, ReceiverDimension::D2);
    let limits = wgpu::Limits {
        max_buffer_size: 256 * 17 - 1,
        ..wgpu::Limits::default()
    };
    assert_eq!(desc.validate(&limits), Ok(()));
    assert_eq!(
        desc.validate_readback(&limits),
        Err(DepthMapError::BufferLimit {
            required: 256 * 17,
            limit: 256 * 17 - 1,
        })
    );
    let exact_limit = wgpu::Limits {
        max_buffer_size: 256 * 17,
        ..limits
    };
    assert_eq!(desc.validate_readback(&exact_limit), Ok(()));
}

#[test]
fn texture_size_overflow_is_rejected_at_maximum_device_dimensions() {
    let desc = DepthMapDescriptor {
        resolution: u32::MAX,
        readback: false,
        ..descriptor(u32::MAX, ReceiverDimension::D2Array)
    };
    let limits = wgpu::Limits {
        max_texture_dimension_2d: u32::MAX,
        max_texture_array_layers: u32::MAX,
        ..wgpu::Limits::default()
    };
    assert_eq!(desc.validate(&limits), Err(DepthMapError::SizeOverflow));
}

#[test]
fn rejects_invalid_dimensions_and_receiver_layers() {
    let limits = wgpu::Limits::default();
    let valid = descriptor(4, ReceiverDimension::D2Array);
    assert!(valid.validate(&limits).is_ok());
    for resolution in [0, limits.max_texture_dimension_2d + 1] {
        let invalid = DepthMapDescriptor {
            resolution,
            ..valid
        };
        assert!(matches!(
            invalid.validate(&limits),
            Err(DepthMapError::Resolution { .. })
        ));
    }
    for layers in [0, limits.max_texture_array_layers + 1] {
        let invalid = DepthMapDescriptor { layers, ..valid };
        assert!(matches!(
            invalid.validate(&limits),
            Err(DepthMapError::Layers { .. })
        ));
    }
    let invalid = DepthMapDescriptor {
        receiver_dimension: ReceiverDimension::D2,
        ..valid
    };
    assert_eq!(
        invalid.validate(&limits),
        Err(DepthMapError::ReceiverLayers)
    );
}
