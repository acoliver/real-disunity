//! Uniform buffers a game declares in batches.
use super::{
    DeclaredBuffer, GameBuffer, GameBufferUsage, GameResourceError, GameResources, filled, index,
    refuse,
};
use worldrunner_render_gpu::census::{ResourceClass, Tracked};

impl GameResources {
    /// Declares uniform buffers with checked sizes and optional initial bytes.
    /// Missing initial values are zero-filled. Every buffer is counted in the generation's
    /// allocation census and budget.
    pub fn declare_uniforms(
        &self,
        label: &str,
        sizes: &[u64],
        initial: Option<&[&[u8]]>,
    ) -> Result<Vec<GameBuffer>, GameResourceError> {
        if initial.is_some_and(|values| values.len() != sizes.len()) {
            return Err(refuse(label, "uniform initial values must match the sizes"));
        }
        let checked = sizes.iter().enumerate().map(|(index, &size)| {
            let length = usize::try_from(size)
                .map_err(|_| refuse(label, "uniform size does not fit this platform"))?;
            if length == 0 {
                return Err(refuse(label, "a uniform buffer needs at least one byte"));
            }
            let provided = initial.and_then(|values| values.get(index).copied());
            if provided.is_some_and(|bytes| bytes.len() != length) {
                return Err(refuse(
                    label,
                    "uniform initial bytes must match the declared size",
                ));
            }
            let padded = size
                .checked_next_multiple_of(wgpu::COPY_BUFFER_ALIGNMENT)
                .ok_or_else(|| refuse(label, "uniform size does not fit this platform"))?;
            Ok((provided, padded))
        });
        let mut planned = Vec::with_capacity(sizes.len());
        for plan in checked {
            planned.push(plan?);
        }
        let total = planned
            .iter()
            .try_fold(0_u64, |sum, (_, bytes)| sum.checked_add(*bytes))
            .ok_or_else(|| refuse(label, "uniform sizes overflow the census budget"))?;
        self.fits(label, total)?;
        let mut created = Vec::with_capacity(planned.len());
        for (provided, bytes) in &planned {
            created.push(self.make_uniform(label, *bytes, *provided)?);
        }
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

    /// Creates one unpublished uniform buffer of `bytes` padded size holding `provided`
    /// bytes, zero-filled past them. The caller admits the whole batch before creating any
    /// buffer, so a refused batch creates nothing.
    fn make_uniform(
        &self,
        label: &str,
        bytes: u64,
        provided: Option<&[u8]>,
    ) -> Result<DeclaredBuffer, GameResourceError> {
        let hold = self.admit(label, bytes)?;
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
                        mapped_at_creation: provided.is_some(),
                    },
                )
                .map_err(|refusal| refusal.to_string())
        };
        let buffer: Result<Tracked<wgpu::Buffer>, String> = if let Some(bytes) = provided {
            filled(&self.device, create, bytes)
        } else {
            let scope = worldrunner_render_gpu::configuration::AllocationScope::new(&self.device);
            let created = create();
            if created.is_ok() {
                scope
                    .finish()
                    .map_err(|error| error.to_string())
                    .and(created)
            } else {
                scope.finish().ok();
                created
            }
        };
        let buffer = buffer.map_err(|reason| GameResourceError::Allocation {
            label: label.to_owned(),
            reason,
        })?;
        Ok(DeclaredBuffer {
            label: label.to_owned(),
            usage: GameBufferUsage::Uniform,
            buffer,
            _hold: hold,
        })
    }
}
