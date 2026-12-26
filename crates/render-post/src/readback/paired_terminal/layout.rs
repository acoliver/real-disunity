//! Pure terminal readback layout validation over observed wgpu descriptors.

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Error {
    ZeroDimension,
    WrongSource,
    WrongCopy,
    WrongStagingUsage,
    WrongStagingSize,
    WrongMapLength,
    AboveRequestCap,
    AboveDeviceLimit,
    AboveHardCap,
    Overflow,
}

pub const BYTES_PER_TEXEL: u64 = 4;
pub const ROW_ALIGNMENT: u64 = 256;
pub const MAX_BYTES_HARD_CAP: u64 = 1 << 30;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SourceSpec {
    pub size: wgpu::Extent3d,
    pub dimension: wgpu::TextureDimension,
    pub format: wgpu::TextureFormat,
    pub mip_count: u32,
    pub sample_count: u32,
    pub usage: wgpu::TextureUsages,
}

#[derive(Debug, Clone, Copy)]
pub struct CopySpec {
    pub lanes: u32,
    pub columns: u32,
    pub stride: [u32; 2],
    pub aspect: wgpu::TextureAspect,
    pub mip_level: u32,
    pub origin: wgpu::Origin3d,
    pub layout: wgpu::TexelCopyBufferLayout,
    pub extent: wgpu::Extent3d,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct StagedSpec {
    pub size: u64,
    pub usage: wgpu::BufferUsages,
    pub map_len: u64,
    pub request_cap: u64,
    pub device_limit: u64,
}

#[derive(Debug, Clone, Copy)]
pub struct Spec {
    pub expected_size: [u32; 2],
    pub source: SourceSpec,
    pub copy: CopySpec,
    pub staging: StagedSpec,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Layout {
    pub width: u32,
    pub height: u32,
    pub row: u64,
    pub pitch: u64,
    pub last_written_end: u64,
    pub map_len: u64,
    pub tight_len: u64,
    pub bytes_per_row: u32,
    pub rows_per_image: u32,
    pub extent: wgpu::Extent3d,
    pub stride: [u32; 2],
}

pub fn validate(spec: &Spec) -> Result<Layout, Error> {
    let [width, height] = spec.expected_size;
    if width == 0 || height == 0 {
        return Err(Error::ZeroDimension);
    }
    let row = u64::from(width)
        .checked_mul(BYTES_PER_TEXEL)
        .ok_or(Error::Overflow)?;
    let pitch = row
        .checked_next_multiple_of(ROW_ALIGNMENT)
        .ok_or(Error::Overflow)?;
    let map_len = pitch
        .checked_mul(u64::from(height))
        .ok_or(Error::Overflow)?;
    let last_written_end = pitch
        .checked_mul(u64::from(height - 1))
        .and_then(|prefix| prefix.checked_add(row))
        .ok_or(Error::Overflow)?;
    let tight_len = row.checked_mul(u64::from(height)).ok_or(Error::Overflow)?;
    validate_source(spec.source, width, height)?;
    validate_copy(spec.copy, width, height, pitch)?;
    validate_staging(spec.staging, map_len)?;
    Ok(Layout {
        width,
        height,
        row,
        pitch,
        last_written_end,
        map_len,
        tight_len,
        bytes_per_row: u32::try_from(pitch).map_err(|_| Error::Overflow)?,
        rows_per_image: height,
        extent: spec.copy.extent,
        stride: spec.copy.stride,
    })
}

fn validate_source(source: SourceSpec, width: u32, height: u32) -> Result<(), Error> {
    let expected_usage = wgpu::TextureUsages::RENDER_ATTACHMENT
        | wgpu::TextureUsages::TEXTURE_BINDING
        | wgpu::TextureUsages::COPY_SRC;
    let expected_extent = wgpu::Extent3d {
        width,
        height,
        depth_or_array_layers: 1,
    };
    if source.size != expected_extent
        || source.dimension != wgpu::TextureDimension::D2
        || !matches!(
            source.format,
            wgpu::TextureFormat::Rgba8UnormSrgb | wgpu::TextureFormat::Bgra8UnormSrgb
        )
        || source.mip_count != 1
        || source.sample_count != 1
        || source.usage != expected_usage
    {
        return Err(Error::WrongSource);
    }
    Ok(())
}

fn validate_copy(copy: CopySpec, width: u32, height: u32, pitch: u64) -> Result<(), Error> {
    let bytes_per_row = Some(u32::try_from(pitch).map_err(|_| Error::Overflow)?);
    let expected_extent = wgpu::Extent3d {
        width,
        height,
        depth_or_array_layers: 1,
    };
    if copy.lanes != 1
        || copy.columns != 1
        || copy.stride != [width, height]
        || copy.aspect != wgpu::TextureAspect::All
        || copy.mip_level != 0
        || copy.origin != wgpu::Origin3d::ZERO
        || copy.layout.offset != 0
        || copy.layout.bytes_per_row != bytes_per_row
        || copy.layout.rows_per_image != Some(height)
        || copy.extent != expected_extent
    {
        return Err(Error::WrongCopy);
    }
    Ok(())
}

fn validate_staging(staging: StagedSpec, map_len: u64) -> Result<(), Error> {
    if staging.usage != wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST {
        return Err(Error::WrongStagingUsage);
    }
    if staging.size != map_len {
        return Err(Error::WrongStagingSize);
    }
    if staging.map_len != map_len {
        return Err(Error::WrongMapLength);
    }
    if staging.size > staging.request_cap {
        return Err(Error::AboveRequestCap);
    }
    if staging.size > staging.device_limit {
        return Err(Error::AboveDeviceLimit);
    }
    if staging.size > MAX_BYTES_HARD_CAP {
        return Err(Error::AboveHardCap);
    }
    Ok(())
}
