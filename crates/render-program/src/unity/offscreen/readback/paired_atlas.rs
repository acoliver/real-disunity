#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Descriptor {
    size: [u32; 2],
    format: wgpu::TextureFormat,
    texel_bytes: u32,
    bytes_per_row: u32,
    buffer_size: u64,
    usage: wgpu::BufferUsages,
}

fn is_exact_atlas_staging(descriptor: Descriptor) -> bool {
    descriptor.size == [8, 8]
        && descriptor.format == wgpu::TextureFormat::Rgba8UnormSrgb
        && descriptor.texel_bytes == 4
        && descriptor.bytes_per_row == 256
        && descriptor.buffer_size == 2048
        && descriptor.usage == (wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST)
}

/// A pending image did not have the exact descriptor required by the atlas bridge.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PairedAtlasError {
    /// At least one size, format, layout, capacity, or usage field differed.
    DescriptorMismatch,
}

impl std::fmt::Display for PairedAtlasError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("pending image is not the exact 8x8 atlas staging descriptor")
    }
}

impl std::error::Error for PairedAtlasError {}

/// Owns the original pending image after its staging descriptor has been authenticated.
pub struct PairedAtlas {
    pending: super::PendingImage,
}

impl PairedAtlas {
    /// Borrows the original staging buffer imported by the pending image's typed readback.
    #[must_use]
    pub fn buffer(&self) -> &wgpu::Buffer {
        &self.pending.buffer
    }

    /// Consumes this bridge and starts the original readback on its staging buffer.
    ///
    /// # Errors
    /// Returns the mapping setup error if the original staging buffer cannot be mapped.
    pub fn begin(
        self,
    ) -> Result<
        worldrunner_render_post::contracts::AsyncReadback,
        worldrunner_render_post::ReadbackError,
    > {
        worldrunner_render_post::contracts::AsyncReadback::begin(&self.pending.buffer, None)
    }
}

impl super::PendingImage {
    /// Validates this pending image's descriptor and retains its original staging allocation.
    ///
    /// # Errors
    /// Returns [`PairedAtlasError::DescriptorMismatch`] when any required descriptor field differs.
    pub fn into_paired_atlas(self) -> Result<PairedAtlas, PairedAtlasError> {
        let descriptor = Descriptor {
            size: self.size,
            format: self.format,
            texel_bytes: self.texel,
            bytes_per_row: self.bytes_per_row,
            buffer_size: self.buffer.size(),
            usage: self.buffer.usage(),
        };
        if !is_exact_atlas_staging(descriptor) {
            return Err(PairedAtlasError::DescriptorMismatch);
        }
        Ok(PairedAtlas { pending: self })
    }
}

#[cfg(test)]
#[path = "paired_atlas_tests.rs"]
mod tests;
