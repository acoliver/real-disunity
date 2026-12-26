//! Identity of the adapter actually selected for rendering.

/// Hardware category reported by wgpu, without name-based guesses.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AdapterClass {
    Discrete,
    Integrated,
    Virtual,
    Software,
    Other,
}

impl From<wgpu::DeviceType> for AdapterClass {
    fn from(value: wgpu::DeviceType) -> Self {
        match value {
            wgpu::DeviceType::DiscreteGpu => Self::Discrete,
            wgpu::DeviceType::IntegratedGpu => Self::Integrated,
            wgpu::DeviceType::VirtualGpu => Self::Virtual,
            wgpu::DeviceType::Cpu => Self::Software,
            wgpu::DeviceType::Other => Self::Other,
        }
    }
}

/// Name, hardware classification and graphics API from one selected adapter.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AdapterIdentity {
    pub name: String,
    pub class: AdapterClass,
    /// The wgpu graphics API used by this adapter, independent of hardware class.
    pub backend: wgpu::Backend,
    /// The adapter's memory where the platform publishes it: Linux DRM sysfs, NVIDIA's
    /// `nvidia-smi`, or two thirds of `hw.memsize` for an integrated macOS GPU. This is `None`
    /// on platforms without a readable source.
    pub memory: Option<worldrunner_render_gpu::adapter_memory::AdapterMemory>,
}

impl AdapterIdentity {
    /// The bytes of memory the adapter can draw from, which texture tiers and upload admission
    /// measure against. A discrete adapter draws from its own VRAM. An integrated adapter draws
    /// from its carve-out and also from the system memory it maps (the DRM GTT), so a small
    /// carve-out does not make it look full. `None` when the size is unknown or the adapter is
    /// software, virtual or unclassified. The census then assumes 8 GiB of device-local memory,
    /// and texture tiers use the census capacity.
    #[must_use]
    pub fn gpu_usable_memory(&self) -> Option<u64> {
        let memory = self.memory?;
        match self.class {
            AdapterClass::Discrete => Some(memory.device_local),
            AdapterClass::Integrated => Some(
                memory
                    .device_local
                    .saturating_add(memory.host_mappable.unwrap_or(0)),
            ),
            AdapterClass::Virtual | AdapterClass::Software | AdapterClass::Other => None,
        }
    }
}

impl From<wgpu::AdapterInfo> for AdapterIdentity {
    fn from(info: wgpu::AdapterInfo) -> Self {
        Self {
            memory: worldrunner_render_gpu::adapter_memory::AdapterMemory::probe(&info),
            name: info.name,
            class: info.device_type.into(),
            backend: info.backend,
        }
    }
}

#[cfg(test)]
#[path = "adapter_usable_tests.rs"]
mod usable_tests;
