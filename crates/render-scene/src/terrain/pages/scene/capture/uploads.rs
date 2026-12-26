use crate::terrain::pages::{
    composition::MaterialImage,
    mip_gpu::{PageInput, PageWriter, hold_input},
    residency::{PendingPage, ResidentPages},
};
use worldrunner_render_gpu::{
    census::{ResourceClass, Tracked},
    configuration::AllocationScope,
    submission::capture::WriteKey,
};
use worldrunner_render_post::{
    FrameError, StageId,
    contracts::{
        AllocationKey, RasterId, ResourceLifetime, ResourceRegistry, Semantic, TypedOperation,
        TypedWork,
    },
};

/// A reserved page and the composed material texels that fill it.
pub(in crate::terrain::pages) struct ComposedPage<'a> {
    pub pending: PendingPage,
    pub image: &'a MaterialImage,
}

/// Capture segments share physical upload identities. The prefix completes before
/// the suffix reuses these budgeted scratch buffers.
pub(in crate::terrain::pages) struct CaptureUploads {
    registry: ResourceRegistry,
    buffers: Vec<(Tracked<wgpu::Buffer>, AllocationKey)>,
    keys: Vec<WriteKey>,
    layered: Vec<crate::terrain::pages::layered_gpu::LayeredScratch>,
    next: usize,
}
impl CaptureUploads {
    pub fn new(
        device: &wgpu::Device,
        cache: &ResidentPages,
        source: Option<&crate::terrain::pages::layered_gpu::LayeredGpuSource>,
    ) -> Result<Self, FrameError> {
        let scope = AllocationScope::new(device);
        let settings = cache.settings();
        let [w, h] = settings.extent();
        let count = settings.parts().upload_bytes_per_frame / cache.page_bytes();
        let mut registry = ResourceRegistry::default();
        let storage = cache.storage();
        let texture = registry.import_leased(
            &storage.texture,
            &storage.owner.lease(),
            Semantic::Unspecified,
            None,
        )?;
        let mut keys = vec![key(texture)];
        let mut buffers = Vec::new();
        let mut layered = Vec::new();
        for _ in 0..count {
            if let Some(source) = source {
                let scratch =
                    crate::terrain::pages::layered_gpu::LayeredScratch::new(device, source, cache)
                        .map_err(|error| super::super::page_error(error.into()))?;
                keys.extend(scratch.keys());
                layered.push(scratch);
            } else {
                let buffer = cache.authority().census().create_buffer(
                    device,
                    "terrain page capture input",
                    ResourceClass::Staging,
                    &wgpu::BufferDescriptor {
                        label: Some("terrain page capture input"),
                        size: u64::from(w) * u64::from(h) * 8,
                        usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::STORAGE,
                        mapped_at_creation: false,
                    },
                )?;
                let allocation =
                    registry.import_buffer(&buffer, ResourceLifetime::FrameLocal, None)?;
                keys.push(key(allocation));
                buffers.push((buffer, allocation));
            }
        }
        scope.finish().map_err(super::super::preparation_error)?;
        Ok(Self {
            registry,
            buffers,
            layered,
            keys,
            next: 0,
        })
    }
    pub fn keys(&self) -> impl Iterator<Item = WriteKey> + '_ {
        self.keys.iter().copied()
    }
    pub fn reset(&mut self) {
        self.next = 0;
    }

    pub fn encode_layered(
        &mut self,
        source: &crate::terrain::pages::layered_gpu::LayeredGpuSource,
        device: &wgpu::Device,
        encoder: &mut wgpu::CommandEncoder,
        cache: &ResidentPages,
        pending: PendingPage,
    ) -> Result<(), FrameError> {
        let scratch = &mut self.layered[self.next];
        self.next += 1;
        scratch
            .encode(source, device, encoder, cache, pending)
            .map_err(super::super::page_error)
    }

    pub fn encode(
        &mut self,
        writer: &PageWriter,
        device: &wgpu::Device,
        encoder: &mut wgpu::CommandEncoder,
        cache: &ResidentPages,
        input: ComposedPage<'_>,
    ) -> Result<(), FrameError> {
        let ComposedPage { pending, image } = input;
        let (buffer, allocation) = &self.buffers[self.next];
        self.next += 1;
        let source = self
            .registry
            .buffer_view(*allocation, 0..buffer.size(), 1)?;
        let bytes = image
            .texels()
            .iter()
            .flat_map(|texel| texel.color.into_iter().chain(texel.normal_roughness))
            .collect();
        let upload = TypedOperation::new(
            RasterId::new(StageId::new("terrain page upload", 0), 1),
            TypedWork::Upload {
                destination: source.clone(),
                bytes,
            },
        );
        hold_input(encoder, buffer.entry().clone()).map_err(super::super::page_error)?;
        writer
            .encode_prepared(
                device,
                encoder,
                cache,
                PageInput {
                    registry: &mut self.registry,
                    pending,
                    source,
                    producers: vec![upload],
                },
            )
            .map_err(super::super::page_error)
    }
}
fn key(allocation: AllocationKey) -> WriteKey {
    WriteKey::Resource {
        id: allocation.id(),
        generation: allocation.generation(),
    }
}
