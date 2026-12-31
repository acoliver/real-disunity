//! What a feature's preparation stages into the frame's encoder: buffer and texture copies and
//! compute dispatches, encoded in staging order once every preparation has succeeded.
use super::{
    AttachmentView, FrameError, PassDeclaration, PassEntry, PreparedCommands, ResourceRef,
};
use crate::plan_hash::{PlanMap, map_with_capacity};
use std::any::Any;

/// One operation staged by a preparation, encoded in staging order.
pub(super) struct BufferRegion {
    pub buffer: wgpu::Buffer,
    pub offset: u64,
}

pub(super) enum Staged {
    Copy {
        source: BufferRegion,
        destination: BufferRegion,
        bytes: u64,
    },
    TextureCopy {
        source: wgpu::TexelCopyTextureInfoBase<wgpu::Texture>,
        destination: wgpu::TexelCopyTextureInfoBase<wgpu::Texture>,
        size: wgpu::Extent3d,
    },
    BufferToTexture {
        source: BufferRegion,
        destination: wgpu::TexelCopyTextureInfoBase<wgpu::Texture>,
        layout: wgpu::TexelCopyBufferLayout,
        size: wgpu::Extent3d,
    },
    Dispatch {
        label: &'static str,
        pipeline: wgpu::ComputePipeline,
        group: wgpu::BindGroup,
        workgroups: [u32; 3],
    },
    Prepared {
        label: &'static str,
        commands: Box<dyn PreparedCommands>,
    },
}
fn owned(info: wgpu::TexelCopyTextureInfo<'_>) -> wgpu::TexelCopyTextureInfoBase<wgpu::Texture> {
    wgpu::TexelCopyTextureInfoBase {
        texture: info.texture.clone(),
        mip_level: info.mip_level,
        origin: info.origin,
        aspect: info.aspect,
    }
}

pub(super) fn borrowed(
    info: &wgpu::TexelCopyTextureInfoBase<wgpu::Texture>,
) -> wgpu::TexelCopyTextureInfo<'_> {
    wgpu::TexelCopyTextureInfo {
        texture: &info.texture,
        mip_level: info.mip_level,
        origin: info.origin,
        aspect: info.aspect,
    }
}

pub struct PrepareContext<'a> {
    device: &'a wgpu::Device,
    pub(super) encoder: &'a mut wgpu::CommandEncoder,
    publications: worldrunner_render_gpu::submission::Publications,
    pub(super) staged: Vec<Staged>,
    pub(super) views: Vec<AttachmentView>,
    resource_index: PlanMap<ResourceRef, usize>,
    /// The positions in `views`, ordered by texture and then by position, so a texture's views
    /// are one run found by binary search.
    pub(super) texture_views: Vec<usize>,
    pub(super) passes: &'a [PassDeclaration],
    pub(super) completed: Vec<PassEntry>,
    /// Physical subresources written by the frame's completed geometry prefix.
    pub(super) prefix_written: Vec<crate::chain::PrefixCell>,
    /// Whether features are preparing, the only time prepared commands may be staged.
    pub(super) preparing: bool,
    /// The views the staged prepared commands write, in staging order.
    pub(super) prepared_written: Vec<ResourceRef>,
    /// The compute passes the frame records and the work staged for each.
    pub(super) compute: super::ComputeStaging,
    pub(super) retained: Vec<wgpu::Buffer>,
    /// What each pass samples, at the pass's index in `passes`, from the frame's checked compile.
    pub(super) sampled: Vec<Vec<super::SampledRead>>,
    resources: Vec<(u64, Box<dyn Any + Send + Sync>)>,
}
impl<'a> PrepareContext<'a> {
    pub fn new(
        device: &'a wgpu::Device,
        encoder: &'a mut wgpu::CommandEncoder,
    ) -> Result<Self, worldrunner_render_gpu::submission::TransactionError> {
        let publications = worldrunner_render_gpu::submission::Publications::for_encoder(encoder)?;
        Ok(Self {
            device,
            encoder,
            publications,
            staged: Vec::new(),
            views: Vec::new(),
            resource_index: PlanMap::default(),
            texture_views: Vec::new(),
            passes: &[],
            completed: Vec::new(),
            prefix_written: Vec::new(),
            preparing: false,
            prepared_written: Vec::new(),
            compute: super::ComputeStaging::default(),
            retained: Vec::new(),
            sampled: Vec::new(),
            resources: Vec::new(),
        })
    }
    /// Whether a validated geometry prefix already encoded this entry in the same frame.
    pub fn completed_in_prefix(&self, entry: PassEntry) -> bool {
        self.completed.contains(&entry)
    }
    pub(crate) fn set_completed_prefix(&mut self, completed: &[PassEntry]) {
        self.completed = completed.to_vec();
    }
    pub fn publications(&self) -> worldrunner_render_gpu::submission::Publications {
        self.publications.clone()
    }

    /// The identity of the transaction this context prepares, distinct for every
    /// frame and every capture segment. A draw prepared under one identity refuses
    /// under another.
    pub fn frame_id(&self) -> u64 {
        self.publications.transaction_id()
    }
    /// Retains a typed frame-local resource until commit takes it or preparation ends.
    ///
    /// # Panics
    /// Panics if a resource of the same type and key is already held.
    pub fn hold_resource<T: Any + Send + Sync>(&mut self, key: u64, resource: T) {
        assert!(
            !self
                .resources
                .iter()
                .any(|(identity, stored)| *identity == key && stored.is::<T>()),
            "duplicate prepared resource"
        );
        self.resources.push((key, Box::new(resource)));
    }
    /// Takes a typed frame-local resource retained under `key`.
    pub fn take_resource<T: Any + Send + Sync>(&mut self, key: u64) -> Option<T> {
        let index = self
            .resources
            .iter()
            .position(|(identity, resource)| *identity == key && resource.is::<T>())?;
        self.resources
            .swap_remove(index)
            .1
            .downcast::<T>()
            .ok()
            .map(|value| *value)
    }
    /// Stages an infallible resident edit in the active prepared frame.
    pub fn publish(&mut self, publish: impl FnOnce() + Send + 'static) {
        self.publications.stage(publish);
    }
    pub(crate) fn set_views(&mut self, views: &[AttachmentView]) {
        self.views = views.to_vec();
        let mut resource_index = map_with_capacity(views.len());
        // Preserve the first match of the ordered view table.
        for (position, view) in views.iter().enumerate().rev() {
            resource_index.insert(view.resource(), position);
        }
        self.resource_index = resource_index;
        let mut texture_views: Vec<usize> = (0..views.len()).collect();
        texture_views.sort_by(|&a, &b| views[a].texture().cmp(views[b].texture()).then(a.cmp(&b)));
        self.texture_views = texture_views;
    }
    pub(crate) fn set_passes(&mut self, passes: &'a [PassDeclaration]) {
        self.passes = passes;
    }
    /// Frame-local checked inputs, available only after full plan validation.
    /// The positions of the views of `texture`, in view order; empty when the frame shows none.
    pub(super) fn views_of(&self, texture: &wgpu::Texture) -> &[usize] {
        let start = self
            .texture_views
            .partition_point(|&position| self.views[position].texture() < texture);
        let end = self
            .texture_views
            .partition_point(|&position| self.views[position].texture() <= texture);
        &self.texture_views[start..end]
    }
    pub fn resource(&self, resource: ResourceRef) -> Result<&AttachmentView, FrameError> {
        self.resource_index
            .get(&resource)
            .map(|&position| &self.views[position])
            .ok_or(FrameError::AttachmentView(resource))
    }
    pub fn device(&self) -> &wgpu::Device {
        self.device
    }
    pub fn copy_buffer(&mut self, source: &wgpu::Buffer, destination: &wgpu::Buffer, bytes: u64) {
        self.copy_buffer_region(source, 0, destination, 0, bytes);
    }
    /// Stages a copy of `bytes` bytes between buffer offsets, encoded after the copies staged
    /// before it. A gather that reads bytes uploaded in this context therefore sees them.
    /// Offsets and `bytes` must be multiples of `wgpu::COPY_BUFFER_ALIGNMENT`.
    pub fn copy_buffer_region(
        &mut self,
        source: &wgpu::Buffer,
        source_offset: u64,
        destination: &wgpu::Buffer,
        destination_offset: u64,
        bytes: u64,
    ) {
        self.staged.push(Staged::Copy {
            source: BufferRegion {
                buffer: source.clone(),
                offset: source_offset,
            },
            destination: BufferRegion {
                buffer: destination.clone(),
                offset: destination_offset,
            },
            bytes,
        });
    }
    /// Stages one compute dispatch of `pipeline` with `group` at set 0, encoded after the copies
    /// and dispatches staged before it, so it reads bytes uploaded or copied earlier in this
    /// context. It shares a compute pass with the compute work staged just before and after it,
    /// inside a debug group of `label`, so `pipeline` must use no other group. A copy staged
    /// between two dispatches ends the pass, so the second dispatch starts a new one.
    ///
    /// The frame checks and holds nothing of it: use it for a pipeline and bind group the feature
    /// owns over its own buffers and textures. Work that writes or reads views of the frame, or
    /// whose resources the frame must hold until it completes, is staged with
    /// [`Self::record_prepared`].
    pub fn dispatch(
        &mut self,
        label: &'static str,
        pipeline: &wgpu::ComputePipeline,
        group: &wgpu::BindGroup,
        workgroups: [u32; 3],
    ) {
        self.staged.push(Staged::Dispatch {
            label,
            pipeline: pipeline.clone(),
            group: group.clone(),
            workgroups,
        });
    }
    /// Stages a copy of `size` texels from `source` to `destination`, encoded after the copies
    /// and dispatches staged before it, so a dispatch staged earlier has written what it copies
    /// and a dispatch staged later reads what it copies. The textures need `COPY_SRC` and
    /// `COPY_DST`, and the regions the copy rules of the format (whole blocks when compressed).
    /// A cancelled or failed frame never encodes it.
    pub fn copy_texture(
        &mut self,
        source: wgpu::TexelCopyTextureInfo<'_>,
        destination: wgpu::TexelCopyTextureInfo<'_>,
        size: wgpu::Extent3d,
    ) {
        self.staged.push(Staged::TextureCopy {
            source: owned(source),
            destination: owned(destination),
            size,
        });
    }
    /// Stages `bytes` for `destination` at `offset`, copied in staging order like
    /// [`Self::copy_buffer_region`]. The bytes are written into the frame authority's reusable
    /// staging now; a cancelled frame never copies them. `bytes` must be a multiple of
    /// `wgpu::COPY_BUFFER_ALIGNMENT` long and fit `destination`, which must allow `COPY_DST`.
    /// An empty upload copies nothing and stages nothing.
    pub fn upload_buffer(&mut self, destination: &wgpu::Buffer, offset: u64, bytes: &[u8]) {
        let size = bytes.len() as u64;
        assert!(
            destination.usage().contains(wgpu::BufferUsages::COPY_DST)
                && offset.is_multiple_of(wgpu::COPY_BUFFER_ALIGNMENT)
                && offset
                    .checked_add(size)
                    .is_some_and(|end| end <= destination.size()),
            "upload of {size} bytes at {offset} does not fit {destination:?}"
        );
        if bytes.is_empty() {
            return;
        }
        let source = self.publications.stage_upload(self.device, bytes);
        self.staged.push(Staged::Copy {
            source: BufferRegion {
                buffer: source.0,
                offset: source.1,
            },
            destination: BufferRegion {
                buffer: destination.clone(),
                offset,
            },
            bytes: size,
        });
    }

    /// Stages tightly packed texels into `destination` at `size`, encoded in staging order.
    /// Rows are padded for encoder copies; a cancelled or failed frame never records the copy.
    ///
    /// The destination format must be uncompressed and support a buffer-to-texture copy.
    pub fn upload_texture(
        &mut self,
        destination: wgpu::TexelCopyTextureInfo<'_>,
        bytes: &[u8],
        size: wgpu::Extent3d,
    ) {
        let format = destination.texture.format();
        let texel_bytes = u64::from(
            format
                .block_copy_size(Some(destination.aspect))
                .expect("texture upload format must support buffer copies"),
        );
        let row_bytes = u64::from(size.width) * texel_bytes;
        let bytes_per_row =
            row_bytes.next_multiple_of(u64::from(wgpu::COPY_BYTES_PER_ROW_ALIGNMENT));
        let tight_len = row_bytes * u64::from(size.height) * u64::from(size.depth_or_array_layers);
        assert_eq!(
            bytes.len() as u64,
            tight_len,
            "texture upload byte count must match its extent"
        );
        let staging_len =
            (bytes_per_row * u64::from(size.height) * u64::from(size.depth_or_array_layers))
                .next_multiple_of(wgpu::COPY_BUFFER_ALIGNMENT);
        let padded = padded_rows(bytes, row_bytes, bytes_per_row, staging_len);
        let alignment = 8 / gcd(8, texel_bytes) * texel_bytes;
        let source = self
            .publications
            .stage_upload_aligned(self.device, &padded, alignment);
        self.staged.push(Staged::BufferToTexture {
            source: BufferRegion {
                buffer: source.0,
                offset: source.1,
            },
            destination: owned(destination),
            layout: wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(u32::try_from(bytes_per_row).expect("row pitch fits u32")),
                rows_per_image: Some(size.height),
            },
            size,
        });
    }
}

/// Copies tightly packed rows into a zeroed buffer of `len` bytes, one row every `pitch` bytes.
fn padded_rows(bytes: &[u8], row: u64, pitch: u64, len: u64) -> Vec<u8> {
    let in_memory = |bytes| usize::try_from(bytes).expect("texture upload fits address space");
    let (row, pitch) = (in_memory(row), in_memory(pitch));
    let mut padded = vec![0; in_memory(len)];
    for (source, target) in bytes.chunks_exact(row).zip(padded.chunks_mut(pitch)) {
        target[..row].copy_from_slice(source);
    }
    padded
}

fn gcd(mut left: u64, mut right: u64) -> u64 {
    while right != 0 {
        (left, right) = (right, left % right);
    }
    left
}
