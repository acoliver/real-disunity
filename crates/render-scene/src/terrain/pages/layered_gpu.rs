//! Typed texture-backed composition through the existing checked executor.
mod admission;
#[cfg(test)]
mod admission_tests;
#[cfg(test)]
mod anisotropy_diagnostics;
#[cfg(test)]
mod anisotropy_reference;
#[cfg(test)]
mod anisotropy_tests;
#[cfg(test)]
mod cached_tests;
#[cfg(test)]
mod candidate_tests;
#[cfg(test)]
mod census_tests;
#[cfg(test)]
mod channel_tests;
#[cfg(test)]
mod finite_footprint_tests;
#[cfg(test)]
mod kernel_tests;
#[cfg(test)]
mod mip_tests;
#[cfg(test)]
mod principal_tests;
#[cfg(test)]
mod resident_tests;
#[cfg(test)]
mod rotation_tests;
mod scratch;
mod source;
pub(crate) mod textures;
pub(crate) use textures::ResidentSource;
#[cfg(test)]
mod source_mip_tests;
pub use admission::LayeredGpuError;
pub(crate) use admission::supported;
pub(crate) use scratch::LayeredScratch;
#[cfg(test)]
mod tests;
use super::{
    layered::LayeredError,
    mip_gpu::{PageEncodeError, PageInput, PageWriter, hold_input},
    residency::{PendingPage, ResidentPages},
    selection::PageKey,
};
use worldrunner_render_gpu::{
    census::{CensusEntry, MemoryCensus, ResourceClass},
    submission::SubmissionAuthority,
};
use worldrunner_render_plan::{
    SceneResources, SceneTerrain, TerrainLayeredLayout, TerrainPageSettings,
};
use worldrunner_render_post::{
    StageId,
    contracts::{
        AccessMode, BufferBinding, BufferBindingKind, BufferUse, BufferUseKind, BufferView,
        CheckedBindings, ContractError, RasterId, ResourceLifetime, ResourceRegistry,
        TypedOperation, TypedWork,
    },
};

pub const LAYERED_WGSL: &str = concat!(
    include_str!("footprint.wgsl"),
    include_str!("layered_gpu.wgsl"),
    // Page footprints are world-space, not screen footprints, so the frame's material mip bias
    // never applies to a bake.
    "fn layered_gradient_scale() -> f32 { return 1.0; }\n",
    include_str!("layered_bake.wgsl")
);

/// The world positions a composition kernel evaluates and the footprint it filters them over.
#[derive(Clone, Copy)]
struct PageSamples<'a> {
    positions: &'a [[f32; 2]],
    /// The world extent one sample covers along each axis; zero evaluates points.
    footprint: [f32; 2],
}

/// The buffer holding the composed products, the operations that fill it and the census counts
/// of its position and product buffers.
pub type ComposedOperations = (BufferView, Vec<TypedOperation>, [CensusEntry; 2]);

/// Immutable texture texels and authored parameters, never precomposed samples.
/// Images retain independent extents and their declared transfer function.
#[derive(Debug)]
pub struct LayeredGpuSource {
    pub(super) anisotropy: worldrunner_render_plan::TextureAnisotropy,
    parameters: Vec<u8>,
    grid: Vec<u8>,
    arrays: Vec<Vec<crate::texture::OwnedPreparedTexture>>,
    resident:
        std::sync::Mutex<std::collections::HashMap<wgpu::Device, std::sync::Arc<ResidentSource>>>,
    /// The composition kernel of each device that has baked pages from this source.
    kernels: std::sync::Mutex<std::collections::HashMap<wgpu::Device, Kernels>>,
    images: Vec<u8>,
    bounds: [f64; 4],
}

impl LayeredGpuSource {
    pub fn new(terrain: &SceneTerrain, resources: &SceneResources) -> Result<Self, LayeredError> {
        terrain.validate().map_err(|_| LayeredError::Source)?;
        terrain
            .layered_source()
            .ok_or(LayeredError::Source)?
            .validate_resources(terrain, resources.textures())
            .map_err(|_| LayeredError::Texture)?;
        let encoded = source::encode(terrain, resources)?;
        encoded.checked_layout().ok_or(LayeredError::Source)?;
        Ok(encoded)
    }

    /// Drops the GPU copies this source keeps for `device`. Holders of a copy keep it alive, so
    /// the copy's bytes leave the census once the last holder drops.
    pub(crate) fn release_resident(&self, device: &wgpu::Device) {
        self.resident
            .lock()
            .expect("source residency lock")
            .remove(device);
    }

    fn checked_layout(&self) -> Option<TerrainLayeredLayout> {
        TerrainLayeredLayout::from_encoded(
            self.parameters.len() as u64,
            self.grid.len() as u64,
            self.images.len() as u64,
            textures::checked_payload_bytes(&self.arrays)?,
        )
    }

    fn layout(&self) -> TerrainLayeredLayout {
        self.checked_layout()
            .expect("validated immutable layered source")
    }

    pub fn input_bytes(&self) -> u64 {
        self.layout().total_bytes()
    }

    /// CPU metadata consists only of sample positions and their footprint; all filtering and material
    /// composition run in WGSL. `writer`, a layered writer for `cache`'s settings, publishes all
    /// three products together.
    pub fn encode_page(
        &self,
        device: &wgpu::Device,
        encoder: &mut wgpu::CommandEncoder,
        writer: &PageWriter,
        cache: &ResidentPages,
        pending: PendingPage,
    ) -> Result<(), PageEncodeError> {
        let [w, h] = cache.settings().extent();
        self.validate_positions(device, u64::from(w) * u64::from(h))?;
        if cache.product_count() != 3 || self.input_bytes() > cache.composition_bytes() {
            return Err(PageEncodeError::Input);
        }
        let positions = self.page_positions(cache.settings(), pending.key());
        let mut registry = ResourceRegistry::default();
        let (output, producers, counted) = self.operations_for(
            device,
            cache.authority(),
            &mut registry,
            PageSamples {
                positions: &positions.0,
                footprint: positions.1,
            },
        )?;
        hold_input(encoder, counted)?;
        writer.encode_prepared(
            device,
            encoder,
            cache,
            PageInput {
                registry: &mut registry,
                pending,
                source: output,
                producers,
            },
        )
    }

    #[expect(
        clippy::cast_possible_truncation,
        reason = "page centers match the CPU reference f32 conversion"
    )]
    fn page_positions(
        &self,
        settings: TerrainPageSettings,
        key: PageKey,
    ) -> (Vec<[f32; 2]>, [f32; 2]) {
        let [w, h] = settings.extent();
        let positions = (0..h)
            .flat_map(|y| {
                (0..w).map(move |x| {
                    let uv = super::composition::source_uv(settings, key, [x, y]);
                    [
                        (self.bounds[0] + uv[0] * self.bounds[2]) as f32,
                        (self.bounds[1] + uv[1] * self.bounds[3]) as f32,
                    ]
                })
            })
            .collect();
        let footprint = std::array::from_fn(|axis| {
            (self.bounds[axis + 2]
                / f64::from(settings.parts().interior[axis])
                / f64::from(1_u32 << key.depth())) as f32
        });
        (positions, footprint)
    }

    /// The caller keeps the returned counts until the submission that runs the operations
    /// completes.
    ///
    /// # Errors
    /// Fails when the device cannot hold the source or the census refuses an input buffer.
    pub fn operations(
        &self,
        device: &wgpu::Device,
        authority: &SubmissionAuthority,
        registry: &mut ResourceRegistry,
        positions: &[[f32; 2]],
    ) -> Result<ComposedOperations, LayeredGpuError> {
        self.operations_for(
            device,
            authority,
            registry,
            PageSamples {
                positions,
                footprint: [0.0; 2],
            },
        )
    }

    fn operations_for(
        &self,
        device: &wgpu::Device,
        authority: &SubmissionAuthority,
        registry: &mut ResourceRegistry,
        samples: PageSamples<'_>,
    ) -> Result<ComposedOperations, LayeredGpuError> {
        let positions = samples.positions;
        self.validate_positions(device, positions.len() as u64)?;
        assert!(!positions.is_empty() && positions.iter().flatten().all(|v| v.is_finite()));
        let mut views = self.import_source(device, authority, registry)?;
        let (inputs, counted) = Self::allocate_inputs(
            (device, authority.census()),
            registry,
            positions.len() as u64,
        )?;
        views.extend(inputs);
        let (output, operations) = self.operations_in(device, registry, samples, &views)?;
        Ok((output, operations, counted))
    }

    /// The position and product buffers of `count` samples, with their census counts.
    fn allocate_inputs(
        (device, census): (&wgpu::Device, &MemoryCensus),
        registry: &mut ResourceRegistry,
        count: u64,
    ) -> Result<([BufferView; 2], [CensusEntry; 2]), LayeredGpuError> {
        let [positions, products] = Self::buffer_sizes(count);
        let (positions, held_positions) = allocate((device, census), registry, positions)?;
        let (products, held_products) = allocate((device, census), registry, products)?;
        Ok(([positions, products], [held_positions, held_products]))
    }

    fn buffer_sizes(count: u64) -> [u64; 2] {
        [count * 8 + 8, count * 16]
    }

    fn operations_in(
        &self,
        device: &wgpu::Device,
        registry: &mut ResourceRegistry,
        samples: PageSamples<'_>,
        views: &[BufferView],
    ) -> Result<(BufferView, Vec<TypedOperation>), ContractError> {
        let PageSamples {
            positions,
            footprint,
        } = samples;
        let position_bytes: Vec<_> = footprint
            .iter()
            .chain(positions.iter().flatten())
            .flat_map(|v| v.to_le_bytes())
            .collect();
        let mut operations = Self::uploads(&position_bytes, views);
        let (textures, filtering) = self.texture_bindings(device, registry)?;
        let group = bindings(device, registry, views, &textures, &filtering)?;
        let pipeline = self.pipeline(device, &group);
        let mut operation = TypedOperation::new(
            id("layered material composition"),
            TypedWork::Compute {
                pipeline,
                bindings: vec![(0, group)],
                workgroups: [
                    u32::try_from(positions.len())
                        .expect("position count")
                        .div_ceil(64),
                    1,
                    1,
                ],
            },
        );
        operation.textures = textures
            .into_iter()
            .map(|entry| {
                worldrunner_render_post::contracts::ResourceUse::read(
                    entry.view,
                    worldrunner_render_post::contracts::UseKind::Sampled,
                )
            })
            .collect::<Vec<_>>()
            .into();
        operation.buffers = views
            .iter()
            .enumerate()
            .map(|(i, view)| {
                if i == 4 {
                    BufferUse::write(view.clone(), BufferUseKind::Storage)
                } else {
                    BufferUse::read(view.clone(), BufferUseKind::Storage)
                }
            })
            .collect::<Vec<_>>()
            .into();
        operations.push(operation);
        Ok((views[4].clone(), operations))
    }

    /// The composition pipeline for groups laid out as `group` is, built on first use with the
    /// device's module, which is compiled once.
    fn pipeline(&self, device: &wgpu::Device, group: &CheckedBindings) -> wgpu::ComputePipeline {
        let mut kernels = self.kernels.lock().expect("composition kernel lock");
        let Kernels { module, pipelines } =
            kernels.entry(device.clone()).or_insert_with(|| Kernels {
                module: super::kernel_module(device, "layered terrain composition", LAYERED_WGSL),
                pipelines: std::collections::HashMap::new(),
            });
        pipelines
            .entry(group.layout_entries().to_vec())
            .or_insert_with(|| pipeline(device, module, group))
            .clone()
    }

    fn uploads(position_bytes: &[u8], views: &[BufferView]) -> Vec<TypedOperation> {
        vec![TypedOperation::new(
            id("layered positions upload"),
            TypedWork::Upload {
                destination: views[3].clone(),
                bytes: position_bytes.to_vec(),
            },
        )]
    }
}
fn allocate(
    (device, census): (&wgpu::Device, &MemoryCensus),
    registry: &mut ResourceRegistry,
    size: u64,
) -> Result<(BufferView, CensusEntry), LayeredGpuError> {
    let buffer = census.create_buffer(
        device,
        "layered terrain input",
        ResourceClass::Staging,
        &wgpu::BufferDescriptor {
            label: Some("layered terrain input"),
            size,
            usage: wgpu::BufferUsages::STORAGE
                | wgpu::BufferUsages::COPY_DST
                | wgpu::BufferUsages::COPY_SRC,
            mapped_at_creation: false,
        },
    )?;
    let key = registry.import_buffer(&buffer, ResourceLifetime::FrameLocal, None)?;
    Ok((
        registry.buffer_view(key, 0..size, 1)?,
        buffer.entry().clone(),
    ))
}
fn id(name: &'static str) -> RasterId {
    RasterId::new(StageId::new(name, 0), 1)
}
/// One device's composition kernel: its module and a pipeline for each binding layout it has
/// been dispatched with. Every page of one cache binds one layout; only direct
/// [`LayeredGpuSource::operations`] calls with another number of positions, whose buffers bind
/// at other sizes, add another.
#[derive(Debug)]
struct Kernels {
    module: wgpu::ShaderModule,
    pipelines: std::collections::HashMap<Vec<wgpu::BindGroupLayoutEntry>, wgpu::ComputePipeline>,
}

fn pipeline(
    device: &wgpu::Device,
    module: &wgpu::ShaderModule,
    group: &CheckedBindings,
) -> wgpu::ComputePipeline {
    let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
        bind_group_layouts: &[Some(group.layout())],
        ..Default::default()
    });
    worldrunner_render_post::compute_pipeline(
        device,
        worldrunner_render_post::ComputeDescriptor {
            label: Some("layered terrain composition"),
            layout: &layout,
            module,
            entry: "bake_layered",
            constants: &[],
        },
    )
}

fn bindings(
    device: &wgpu::Device,
    registry: &ResourceRegistry,
    views: &[BufferView],
    textures: &[worldrunner_render_post::contracts::TextureBinding],
    samplers: &[worldrunner_render_post::contracts::SamplerBinding],
) -> Result<CheckedBindings, ContractError> {
    let buffers: Vec<_> = views
        .iter()
        .enumerate()
        .map(|(i, view)| BufferBinding {
            binding: u32::try_from(i).expect("five bindings"),
            visibility: wgpu::ShaderStages::COMPUTE,
            view: view.clone(),
            kind: BufferBindingKind::Storage(if i == 4 {
                AccessMode::Write
            } else {
                AccessMode::Read
            }),
            dynamic_offset: None,
        })
        .collect();
    CheckedBindings::build_with_resources(device, registry, textures, &buffers, samplers)
}
