//! Uniform buffers a game declares in batches.
use super::{
    DeclaredBuffer, GameBuffer, GameBufferUsage, GameResourceError, GameResources, filled, index,
    memory_error, refuse,
};
use worldrunner_render_gpu::census::{ResourceClass, Tracked};

impl GameResources {
    /// Declares uniform buffers with checked sizes and optional initial bytes.
    /// Missing initial values are zero-filled. Every buffer is counted in the generation's
    /// allocation census and budget. A refused batch publishes no handles; any buffers already
    /// created are dropped and their census counts are released.
    pub fn declare_uniforms(
        &self,
        label: &str,
        sizes: &[u64],
        initial: Option<&[&[u8]]>,
    ) -> Result<Vec<GameBuffer>, GameResourceError> {
        if initial.is_some_and(|values| values.len() != sizes.len()) {
            return Err(refuse(label, "uniform initial values must match the sizes"));
        }
        let mut created = Vec::with_capacity(sizes.len());
        for (slot, &size) in sizes.iter().enumerate() {
            let length = usize::try_from(size)
                .map_err(|_| refuse(label, "uniform size does not fit this platform"))?;
            if length == 0 {
                return Err(refuse(label, "a uniform buffer needs at least one byte"));
            }
            let provided = initial.and_then(|values| values.get(slot).copied());
            if provided.is_some_and(|bytes| bytes.len() != length) {
                return Err(refuse(
                    label,
                    "uniform initial bytes must match the declared size",
                ));
            }
            let bytes = size
                .checked_next_multiple_of(wgpu::COPY_BUFFER_ALIGNMENT)
                .ok_or_else(|| refuse(label, "uniform size does not fit this platform"))?;
            if bytes > self.device.limits().max_buffer_size {
                return Err(GameResourceError::Allocation {
                    label: label.to_owned(),
                    reason: format!(
                        "uniform requires {bytes} bytes, device limit is {}",
                        self.device.limits().max_buffer_size
                    ),
                });
            }
            created.push(self.make_uniform(label, bytes, provided)?);
        }
        let total = created
            .iter()
            .map(|buffer| buffer.buffer.size())
            .sum::<u64>();
        let mut store = self.store.write();
        store.bytes += total;
        let handles = created
            .into_iter()
            .map(|declared| {
                store.buffers.push(declared);
                GameBuffer {
                    store: self.id,
                    index: index(store.buffers.len()),
                }
            })
            .collect();
        Ok(handles)
    }

    /// Creates one census-counted uniform buffer of `bytes` padded size holding `provided`.
    fn make_uniform(
        &self,
        label: &str,
        bytes: u64,
        provided: Option<&[u8]>,
    ) -> Result<DeclaredBuffer, GameResourceError> {
        let census = self.authority.census().clone();
        let device = self.device.clone();
        let create = || {
            census
                .create_buffer(
                    &device,
                    label,
                    ResourceClass::Uniform,
                    &wgpu::BufferDescriptor {
                        label: Some(label),
                        size: bytes,
                        usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
                        mapped_at_creation: true,
                    },
                )
                .map_err(|refusal| memory_error(label, refusal))
        };
        let zeros;
        let contents = if let Some(contents) = provided {
            contents
        } else {
            let length = usize::try_from(bytes)
                .map_err(|_| refuse(label, "uniform size does not fit this platform"))?;
            zeros = vec![0; length];
            &zeros
        };
        let buffer: Tracked<wgpu::Buffer> = filled(&self.device, label, create, contents)?;
        Ok(DeclaredBuffer {
            label: label.to_owned(),
            usage: GameBufferUsage::Uniform,
            buffer,
        })
    }
}
