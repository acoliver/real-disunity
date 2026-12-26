//! Dynamic resource operations, with counters at the GPU boundary for publish regressions.
use crate::{texture::PreparedTexture, upload};
use wgpu::{BufferUsages, Device};
use worldrunner_render_gpu::census::{MemoryCensus, MemoryRefusal, Tracked};
use worldrunner_render_gpu::submission::SubmissionAuthority;
use worldrunner_render_gpu::texture::UploadError;

pub(super) fn upload_buffer(
    device: &Device,
    census: &MemoryCensus,
    label: &str,
    usage: BufferUsages,
    bytes: &[u8],
) -> Result<Tracked<wgpu::Buffer>, MemoryRefusal> {
    #[cfg(all(test, feature = "test-support"))]
    observe(|work| work.buffer_creations += 1);
    worldrunner_render_gpu::resource::upload_buffer(device, census, label, usage, bytes)
}

pub(crate) fn upload_texture(
    device: &Device,
    authority: &SubmissionAuthority,
    prepared: &PreparedTexture<'_>,
) -> Result<Tracked<wgpu::Texture>, UploadError> {
    let texture = upload::upload_texture(device, authority, prepared)?;
    #[cfg(all(test, feature = "test-support"))]
    observe(|work| work.texture_uploads += 1);
    Ok(texture)
}

#[cfg(all(test, feature = "test-support"))]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct GpuWork {
    pub texture_uploads: usize,
    pub plane_allocations: usize,
    pub plane_writes: usize,
    pub buffer_creations: usize,
    pub buffer_writes: usize,
    pub material_bindings: usize,
}

#[cfg(all(test, feature = "test-support"))]
thread_local! {
    static WORK: std::cell::Cell<GpuWork> = const { std::cell::Cell::new(GpuWork {
        texture_uploads: 0,
        plane_allocations: 0,
        plane_writes: 0, buffer_creations: 0, buffer_writes: 0, material_bindings: 0,
    }) };
}

#[cfg(all(test, feature = "test-support"))]
pub(super) fn observe(change: impl FnOnce(&mut GpuWork)) {
    let mut work = WORK.get();
    change(&mut work);
    WORK.set(work);
}

#[cfg(all(test, feature = "test-support"))]
pub(crate) fn measure(action: impl FnOnce()) -> GpuWork {
    WORK.set(GpuWork::default());
    action();
    WORK.take()
}
