use super::{Descriptor, is_exact_atlas_staging};

fn descriptor() -> Descriptor {
    Descriptor {
        size: [8, 8],
        format: wgpu::TextureFormat::Rgba8UnormSrgb,
        texel_bytes: 4,
        bytes_per_row: 256,
        buffer_size: 2048,
        usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST,
    }
}

#[test]
fn accepts_the_whole_expected_descriptor() {
    assert!(is_exact_atlas_staging(descriptor()));
}

#[test]
fn rejects_wrong_extent() {
    assert!(!is_exact_atlas_staging(Descriptor {
        size: [8, 7],
        ..descriptor()
    }));
}

#[test]
fn rejects_wrong_format() {
    assert!(!is_exact_atlas_staging(Descriptor {
        format: wgpu::TextureFormat::Rgba8Unorm,
        ..descriptor()
    }));
}

#[test]
fn rejects_wrong_texel_size() {
    assert!(!is_exact_atlas_staging(Descriptor {
        texel_bytes: 8,
        ..descriptor()
    }));
}

#[test]
fn rejects_wrong_row_pitch() {
    assert!(!is_exact_atlas_staging(Descriptor {
        bytes_per_row: 512,
        ..descriptor()
    }));
}

#[test]
fn rejects_extra_map_capacity() {
    assert!(!is_exact_atlas_staging(Descriptor {
        buffer_size: 4096,
        ..descriptor()
    }));
}

#[test]
fn rejects_capacity_ending_at_last_written_texel() {
    assert!(!is_exact_atlas_staging(Descriptor {
        buffer_size: 1824,
        ..descriptor()
    }));
}

#[test]
fn rejects_missing_map_read_usage() {
    assert!(!is_exact_atlas_staging(Descriptor {
        usage: wgpu::BufferUsages::COPY_DST,
        ..descriptor()
    }));
}

#[test]
fn rejects_missing_copy_destination_usage() {
    assert!(!is_exact_atlas_staging(Descriptor {
        usage: wgpu::BufferUsages::MAP_READ,
        ..descriptor()
    }));
}

#[test]
fn rejects_extra_usage_bits() {
    assert!(!is_exact_atlas_staging(Descriptor {
        usage: descriptor().usage | wgpu::BufferUsages::COPY_SRC,
        ..descriptor()
    }));
}

#[test]
fn rejects_combined_descriptor_drift() {
    assert!(!is_exact_atlas_staging(Descriptor {
        size: [8, 7],
        format: wgpu::TextureFormat::Rgba8Unorm,
        texel_bytes: 8,
        bytes_per_row: 512,
        buffer_size: 4096,
        usage: wgpu::BufferUsages::COPY_SRC,
    }));
}
