#[cfg(test)]
mod tests;

#[derive(Clone, Copy)]
pub struct Source {
    pub size: wgpu::Extent3d,
    pub format: wgpu::TextureFormat,
    pub dimension: wgpu::TextureDimension,
    pub mips: u32,
    pub samples: u32,
    pub usage: wgpu::TextureUsages,
}

#[derive(Clone, Copy)]
pub struct Limits {
    pub device_side: u32,
    pub experiment_extent: [u32; 2],
    pub device_bytes: u64,
    pub experiment_bytes: u64,
}

#[derive(Debug, Eq, PartialEq)]
pub enum LayoutError {
    Extent,
    Source,
    Bytes,
}

#[derive(Debug, Eq, PartialEq)]
pub struct Layout {
    pub row: u32,
    pub pitch: u32,
    pub payload_end: u64,
    pub map_len: u64,
}

impl Source {
    pub fn for_view(view: &wgpu::TextureView) -> Self {
        let texture = view.texture();
        Self {
            size: texture.size(),
            format: texture.format(),
            dimension: texture.dimension(),
            mips: texture.mip_level_count(),
            samples: texture.sample_count(),
            usage: texture.usage(),
        }
    }

    fn matches(self, width: u32, height: u32) -> bool {
        self.size
            == (wgpu::Extent3d {
                width,
                height,
                depth_or_array_layers: 1,
            })
            && self.dimension == wgpu::TextureDimension::D2
            && self.mips == 1
            && self.samples == 1
            && matches!(
                self.format,
                wgpu::TextureFormat::Rgba8UnormSrgb | wgpu::TextureFormat::Bgra8UnormSrgb
            )
            && self
                .usage
                .contains(wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC)
    }
}

impl Limits {
    pub fn for_device(
        device: &wgpu::Device,
        experiment_extent: [u32; 2],
        experiment_bytes: u64,
    ) -> Self {
        let limits = device.limits();
        Self {
            device_side: limits.max_texture_dimension_2d,
            experiment_extent,
            device_bytes: limits.max_buffer_size,
            experiment_bytes,
        }
    }
}

impl Layout {
    pub fn checked(
        requested: [u32; 2],
        source: Source,
        limits: Limits,
    ) -> Result<Self, LayoutError> {
        let [width, height] = requested;
        if requested
            .into_iter()
            .zip(limits.experiment_extent)
            .any(|(side, experiment)| side == 0 || side > limits.device_side || side > experiment)
        {
            return Err(LayoutError::Extent);
        }
        if !source.matches(width, height) {
            return Err(LayoutError::Source);
        }
        let row = width.checked_mul(4).ok_or(LayoutError::Bytes)?;
        let align = wgpu::COPY_BYTES_PER_ROW_ALIGNMENT;
        let pitch = row
            .checked_next_multiple_of(align)
            .ok_or(LayoutError::Bytes)?;
        // Products of the two u32 operands fit in u64; row <= pitch.
        let map_len = u64::from(pitch) * u64::from(height);
        let payload_end = map_len - u64::from(pitch - row);
        if map_len > limits.device_bytes.min(limits.experiment_bytes) {
            return Err(LayoutError::Bytes);
        }
        Ok(Self {
            row,
            pitch,
            payload_end,
            map_len,
        })
    }
}
