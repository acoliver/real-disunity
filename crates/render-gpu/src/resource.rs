//! Retained binding resources with caller-owned shader contracts.
use crate::census::{MemoryCensus, MemoryRefusal, ResourceClass, Tracked};

/// Uploads encoded bytes without an unsafe host-structure cast. Empty buffers remain valid.
/// The buffer is counted in `census` under `label` until the returned handle drops.
///
/// # Errors
/// [`MemoryRefusal`] when the census refuses the buffer's bytes.
pub fn upload_buffer(
    device: &wgpu::Device,
    census: &MemoryCensus,
    label: &str,
    usage: wgpu::BufferUsages,
    bytes: &[u8],
) -> Result<Tracked<wgpu::Buffer>, MemoryRefusal> {
    census.create_buffer_init(
        device,
        label,
        ResourceClass::Uniform,
        &wgpu::util::BufferInitDescriptor {
            label: Some(label),
            contents: bytes,
            usage: usage | wgpu::BufferUsages::COPY_DST,
        },
    )
}

/// Uploads encoded bytes for a caller whose admission already counted them, for example a
/// runtime ledger that admitted the set before creating it. The buffer is counted in `census`
/// under `label` until the returned handle drops.
///
/// # Errors
/// [`MemoryRefusal`] when the device reports a failed allocation.
pub fn upload_buffer_reserved(
    device: &wgpu::Device,
    census: &MemoryCensus,
    label: &str,
    usage: wgpu::BufferUsages,
    bytes: &[u8],
) -> Result<Tracked<wgpu::Buffer>, MemoryRefusal> {
    census.create_buffer_init_reserved(
        device,
        label,
        ResourceClass::Uniform,
        &wgpu::util::BufferInitDescriptor {
            label: Some(label),
            contents: bytes,
            usage: usage | wgpu::BufferUsages::COPY_DST,
        },
    )
}

/// A prepared uniform, texture bindings and sampler.
/// The supplied layout remains authoritative for visibility, dimensions and sample types.
#[derive(Debug)]
pub struct PreparedMaterial {
    pub uniform: Tracked<wgpu::Buffer>,
    pub bind_group: wgpu::BindGroup,
}

#[derive(Clone, Copy, Debug)]
pub struct MaterialDescriptor<'a> {
    pub label: &'a str,
    pub layout: &'a wgpu::BindGroupLayout,
    pub uniform_bytes: &'a [u8],
    pub textures: &'a [&'a wgpu::TextureView],
    pub sampler: &'a wgpu::Sampler,
    /// `None` retains the SDK uniform/textures/sampler consecutive convention.
    pub bindings: Option<MaterialBindings<'a>>,
}

/// Caller-owned shader binding numbers; order matches `MaterialDescriptor::textures`.
#[derive(Clone, Copy, Debug)]
pub struct MaterialBindings<'a> {
    pub uniform: u32,
    pub textures: &'a [u32],
    pub sampler: u32,
}

impl PreparedMaterial {
    /// # Panics
    /// An explicit binding map must supply one number per texture. Layout compatibility and
    /// duplicate binding numbers remain wgpu validation errors under the caller's error policy.
    ///
    /// # Errors
    /// The census refusal when the uniform does not fit the device's free memory.
    pub fn new(
        device: &wgpu::Device,
        census: &MemoryCensus,
        descriptor: MaterialDescriptor<'_>,
    ) -> Result<Self, crate::census::MemoryRefusal> {
        let MaterialDescriptor {
            label,
            layout,
            uniform_bytes,
            textures,
            sampler,
            bindings,
        } = descriptor;
        if let Some(bindings) = bindings {
            assert_eq!(
                bindings.textures.len(),
                textures.len(),
                "one binding number per texture is required"
            );
        }
        let uniform = upload_buffer(
            device,
            census,
            label,
            wgpu::BufferUsages::UNIFORM,
            uniform_bytes,
        )?;
        let mut entries = Vec::with_capacity(textures.len() + 2);
        entries.push(wgpu::BindGroupEntry {
            binding: bindings.map_or(0, |bindings| bindings.uniform),
            resource: uniform.as_entire_binding(),
        });
        for (index, view) in textures.iter().enumerate() {
            entries.push(wgpu::BindGroupEntry {
                binding: bindings.map_or_else(
                    || u32::try_from(index + 1).expect("binding count fits u32"),
                    |bindings| bindings.textures[index],
                ),
                resource: wgpu::BindingResource::TextureView(view),
            });
        }
        entries.push(wgpu::BindGroupEntry {
            binding: bindings.map_or_else(
                || u32::try_from(textures.len() + 1).expect("binding count fits u32"),
                |bindings| bindings.sampler,
            ),
            resource: wgpu::BindingResource::Sampler(sampler),
        });
        let bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some(label),
            layout,
            entries: &entries,
        });
        Ok(Self {
            uniform,
            bind_group,
        })
    }
}

#[cfg(test)]
mod census_tests {
    use super::*;
    use crate::census::{MemoryCensus, MemoryRefusal, ResourceClass};

    #[test]
    fn upload_buffer_counts_in_the_census_until_it_drops() {
        let gpu =
            crate::test_support::TestGpu::shared(&crate::device::DeviceRequirements::default())
                .unwrap();
        let census = MemoryCensus::new();
        let buffer = upload_buffer(
            &gpu.device,
            &census,
            "census resource",
            wgpu::BufferUsages::UNIFORM,
            &[0u8; 32],
        )
        .unwrap();
        assert_eq!(buffer.size(), 32);
        assert_eq!(census.snapshot().get(ResourceClass::Uniform), 32);
        drop(buffer);
        assert_eq!(census.snapshot().total(), 0);
    }

    #[test]
    fn upload_buffer_refuses_when_the_census_has_no_room() {
        let gpu =
            crate::test_support::TestGpu::shared(&crate::device::DeviceRequirements::default())
                .unwrap();
        let census = MemoryCensus::new();
        census.set_device_local(crate::census::HEADROOM_BYTES + 4);
        let refused = upload_buffer(
            &gpu.device,
            &census,
            "census resource",
            wgpu::BufferUsages::UNIFORM,
            &[0u8; 32],
        );
        assert!(matches!(refused, Err(MemoryRefusal { .. })));
        assert_eq!(census.snapshot().total(), 0);
    }

    #[test]
    fn upload_buffer_admits_backing_bytes_beside_another_owners_reservation() {
        let gpu =
            crate::test_support::TestGpu::shared(&crate::device::DeviceRequirements::default())
                .unwrap();
        let census = MemoryCensus::new();
        census.set_capacity(15);
        let peer = census.track_owned(ResourceClass::Mesh, "peer live", 7);
        let reservation = census
            .reserve(ResourceClass::Staging, "peer reservation", 1)
            .unwrap();
        let bytes = [1, 2, 3, 4, 5];

        let refusal = upload_buffer(
            &gpu.device,
            &census,
            "caller upload",
            wgpu::BufferUsages::UNIFORM,
            &bytes,
        )
        .unwrap_err();
        assert_eq!(refusal.owner, "caller upload");
        assert_eq!(refusal.class, ResourceClass::Uniform);
        assert_eq!(refusal.bytes, 8);
        assert_eq!(refusal.free, 7);
        assert!(refusal.cause.is_none());
        assert_eq!(census.snapshot().total(), 7);
        assert_eq!(census.snapshot().get(ResourceClass::Uniform), 0);
        assert_eq!(census.free(), Some(7));
        assert_eq!(reservation.owner(), "peer reservation");
        assert_eq!(reservation.bytes(), 1);

        drop(reservation);
        assert_eq!(census.free(), Some(8));
        let buffer = upload_buffer(
            &gpu.device,
            &census,
            "caller upload",
            wgpu::BufferUsages::UNIFORM,
            &bytes,
        )
        .unwrap();
        assert_eq!(buffer.size(), 8);
        assert_eq!(census.snapshot().get(ResourceClass::Uniform), 8);
        assert_eq!(census.snapshot().total(), 15);

        let clone = buffer.clone();
        drop(buffer);
        assert_eq!(census.snapshot().get(ResourceClass::Uniform), 8);
        drop(clone);
        assert_eq!(census.snapshot().get(ResourceClass::Uniform), 0);
        assert_eq!(census.snapshot().total(), 7);
        assert_eq!(census.free(), Some(8));
        drop(peer);
    }
}
