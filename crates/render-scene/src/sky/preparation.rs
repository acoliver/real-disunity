//! Bounded environment filtering jobs recorded through the queue's submission authority.
//! No resource becomes observable until its transaction submits; cancellation drops the work.
pub mod authored;
mod uploaded;
use crate::shader::rewrite::ShaderRewrite;
use worldrunner_render_gpu::{
    census::{CensusEntry, MemoryCensus, MemoryRefusal, ResourceClass, Tracked},
    configuration::{AllocationBudget, AllocationSet},
    submission::{Publications, SubmitError, TransactionStatus},
};

const SOURCE: &str = concat!(
    worldrunner_render_lighting::lighting_wgsl!(),
    include_str!("preparation.wgsl")
);
fn integration_source(intensity: u32) -> std::borrow::Cow<'static, str> {
    if intensity == 1_000_000 {
        return SOURCE.into();
    }
    let old = "value=vec4(brdf(uv.x,uv.y),0.0,1.0);";
    let source = SOURCE.anchored(
        "sky::preparation::integration_source",
        1,
        old,
        "value=vec4(brdf(uv.x,uv.y)*PREPARED_SPECULAR_INTENSITY,0.0,1.0);",
    );
    format!("{source}\noverride PREPARED_SPECULAR_INTENSITY: f32 = 1.0;\n").into()
}

#[derive(Clone, Copy, Debug)]
pub struct EnvironmentPreparation {
    pub convention: worldrunner_render_plan::SceneSpecularConvention,
    pub cube_size: u32,
    pub mip_count: u32,
    pub lut_size: u32,
    pub samples: u32,
    /// Scales the split-sum specular coefficients once, independently of diffuse.
    pub specular_intensity_micro: u32,
    /// Source LOD is capped at max(0, source mip count minus this value).
    /// One preserves the full source mip chain.
    pub source_lod_tail: u32,
}
impl EnvironmentPreparation {
    pub fn allocations(self) -> Result<AllocationSet, PreparationError> {
        if self.cube_size == 0
            || !self.cube_size.is_power_of_two()
            || self.cube_size > 1024
            || self.mip_count == 0
            || self.mip_count > self.cube_size.ilog2() + 1
            || self.lut_size == 0
            || self.lut_size > 1024
            || self.samples == 0
            || self.samples > 4096
            || self.specular_intensity_micro > 64_000_000
            || self.source_lod_tail == 0
            || self.source_lod_tail > 32
        {
            return Err(PreparationError::Settings);
        }
        let mut set = AllocationSet::default();
        set.texture(
            "filtered environment",
            [self.cube_size, self.cube_size, 6],
            wgpu::TextureFormat::Rgba16Float,
            [self.mip_count, 1],
            1,
        );
        set.texture(
            "integrated BRDF",
            [self.lut_size, self.lut_size, 1],
            wgpu::TextureFormat::Rgba16Float,
            [1, 1],
            1,
        );
        set.buffer("environment job uniforms", 32, self.mip_count + 1);
        Ok(set)
    }
}
#[derive(Debug, thiserror::Error)]
pub enum PreparationError {
    #[error("invalid environment preparation settings")]
    Settings,
    #[error("environment allocation exceeds budget or device limits")]
    Budget,
    #[error("environment source must be a linear floating-point cube")]
    Source,
    #[error(transparent)]
    Transaction(#[from] worldrunner_render_gpu::submission::TransactionError),
    #[error(transparent)]
    Memory(#[from] worldrunner_render_gpu::census::MemoryRefusal),
    #[error(transparent)]
    Submission(#[from] SubmitError),
    #[error("environment preparation has not submitted")]
    NotSubmitted,
}
#[derive(Debug)]
pub struct PreparedEnvironmentMaps {
    cube: wgpu::Texture,
    lut: wgpu::Texture,
    authored_brdf: Option<AuthoredBrdfTable>,
    baked_specular_intensity_micro: u32,
    specular_intensity_micro: u32,
    transaction: Option<Publications>,
    convention: worldrunner_render_plan::SceneSpecularConvention,
    /// The census counts of `cube` and `lut` when preparation created them.
    counted: Option<[CensusEntry; 2]>,
    _integration_parameters: Vec<worldrunner_render_gpu::census::Tracked<wgpu::Buffer>>,
}
impl PreparedEnvironmentMaps {
    /// Cube-radiance scale; preparation intensity is already baked into the LUT.
    pub const fn specular_intensity_micro(&self) -> u32 {
        self.specular_intensity_micro
    }
    pub const fn convention(&self) -> worldrunner_render_plan::SceneSpecularConvention {
        self.convention
    }
    /// Queue ordering permits use after submission without a CPU wait.
    pub fn views(&self) -> Result<(wgpu::TextureView, wgpu::TextureView), PreparationError> {
        if self.status() != TransactionStatus::Submitted {
            return Err(PreparationError::NotSubmitted);
        }
        Ok((
            self.cube.create_view(&wgpu::TextureViewDescriptor {
                dimension: Some(wgpu::TextureViewDimension::Cube),
                ..Default::default()
            }),
            self.authored_brdf
                .as_ref()
                .filter(|_| self.baked_specular_intensity_micro == 1_000_000)
                .map_or_else(
                    || {
                        self.lut
                            .create_view(&wgpu::TextureViewDescriptor::default())
                    },
                    |table| table.view.clone(),
                ),
        ))
    }
    /// The submitted cube with its census count, for a caller that keeps only the cube.
    pub(crate) fn into_counted_cube(self) -> Result<Tracked<wgpu::Texture>, PreparationError> {
        if self.status() != TransactionStatus::Submitted {
            return Err(PreparationError::NotSubmitted);
        }
        let [cube, _] = self.counted.ok_or(PreparationError::Source)?;
        Ok(Tracked::new(self.cube, cube))
    }
    pub fn status(&self) -> TransactionStatus {
        self.transaction
            .as_ref()
            .map_or(TransactionStatus::Submitted, Publications::status)
    }
}

/// Record both jobs in the current authority-owned encoder. Source storage remains caller-owned
/// and must already be included in that caller's budget; this budget covers generated resources.
pub fn encode(
    device: &wgpu::Device,
    census: &worldrunner_render_gpu::census::MemoryCensus,
    encoder: &mut wgpu::CommandEncoder,
    source: &wgpu::TextureView,
    settings: EnvironmentPreparation,
    budget: AllocationBudget,
) -> Result<PreparedEnvironmentMaps, PreparationError> {
    Publications::for_encoder(encoder)?;
    let allocations = settings.allocations()?;
    let required = allocations
        .validate(&device.limits())
        .map_err(|_| PreparationError::Budget)?;
    if required > budget.0 {
        return Err(PreparationError::Budget);
    }
    validate_source(device, source)?;
    let cube = counted_texture(
        (device, census),
        "filtered environment",
        &descriptor(settings.cube_size, 6, settings.mip_count),
    )?;
    let lut = counted_texture(
        (device, census),
        "integrated BRDF",
        &descriptor(settings.lut_size, 1, 1),
    )?;
    let job = Integration::new(device, source, settings.specular_intensity_micro);
    let mut integration_parameters = Vec::with_capacity(settings.mip_count as usize + 1);
    for mip in 0..=settings.mip_count {
        integration_parameters.push(job.dispatch(
            census,
            encoder,
            if mip == settings.mip_count {
                &lut
            } else {
                &cube
            },
            settings,
            mip,
        )?);
    }
    recorded_maps(encoder, [cube, lut], settings, integration_parameters)
}
/// Creates a preparation output once its bytes are admitted.
fn counted_texture(
    (device, census): (&wgpu::Device, &MemoryCensus),
    owner: &str,
    descriptor: &wgpu::TextureDescriptor<'_>,
) -> Result<Tracked<wgpu::Texture>, MemoryRefusal> {
    census.create_texture(device, owner, ResourceClass::Texture, descriptor)
}
/// The maps whose jobs `encoder` recorded. They stay counted while the maps live and, if the
/// maps drop first, until the frame completes.
fn recorded_maps(
    encoder: &wgpu::CommandEncoder,
    [cube, lut]: [Tracked<wgpu::Texture>; 2],
    settings: EnvironmentPreparation,
    integration_parameters: Vec<Tracked<wgpu::Buffer>>,
) -> Result<PreparedEnvironmentMaps, PreparationError> {
    let counted = [cube.entry().clone(), lut.entry().clone()];
    crate::frame_hold::hold_for_frame(encoder, counted.clone())?;
    Ok(PreparedEnvironmentMaps {
        cube: cube.resource(),
        lut: lut.resource(),
        counted: Some(counted),
        transaction: Some(Publications::for_encoder(encoder)?),
        convention: settings.convention,
        authored_brdf: None,
        baked_specular_intensity_micro: settings.specular_intensity_micro,
        specular_intensity_micro: 1_000_000,
        _integration_parameters: integration_parameters,
    })
}
fn validate_source(
    device: &wgpu::Device,
    source: &wgpu::TextureView,
) -> Result<(), PreparationError> {
    let texture = source.texture();
    let format = texture.format();
    if texture.width() != texture.height()
        || texture.depth_or_array_layers() != 6
        || texture.dimension() != wgpu::TextureDimension::D2
        || texture.sample_count() != 1
        || !matches!(
            format,
            wgpu::TextureFormat::Rgba16Float | wgpu::TextureFormat::Bc6hRgbUfloat
        )
        || !texture
            .usage()
            .contains(wgpu::TextureUsages::TEXTURE_BINDING)
    {
        return Err(PreparationError::Source);
    }
    if format == wgpu::TextureFormat::Bc6hRgbUfloat
        && !device
            .features()
            .contains(wgpu::Features::TEXTURE_COMPRESSION_BC)
    {
        return Err(PreparationError::Source);
    }
    Ok(())
}
impl From<worldrunner_render_plan::SceneSpecularPreparation> for EnvironmentPreparation {
    fn from(value: worldrunner_render_plan::SceneSpecularPreparation) -> Self {
        Self {
            convention: value.convention,
            cube_size: value.cube_size,
            mip_count: value.mip_count,
            samples: value.samples,
            source_lod_tail: value.source_lod_tail,
            lut_size: 1,
            specular_intensity_micro: 1_000_000,
        }
    }
}
struct Integration<'a> {
    device: &'a wgpu::Device,
    source: &'a wgpu::TextureView,
    pipeline: wgpu::ComputePipeline,
    sampler: wgpu::Sampler,
}
impl<'a> Integration<'a> {
    fn new(device: &'a wgpu::Device, source: &'a wgpu::TextureView, intensity: u32) -> Self {
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("environment integration"),
            source: wgpu::ShaderSource::Wgsl(integration_source(intensity)),
        });
        let constants = if intensity == 1_000_000 {
            vec![]
        } else {
            vec![("PREPARED_SPECULAR_INTENSITY", f64::from(intensity) / 1e6)]
        };
        let pipeline = device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
            label: Some("environment integration"),
            layout: None,
            module: &shader,
            entry_point: Some("integrate"),
            compilation_options: wgpu::PipelineCompilationOptions {
                constants: &constants,
                ..Default::default()
            },
            cache: None,
        });
        let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("environment source"),
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            mipmap_filter: wgpu::MipmapFilterMode::Linear,
            ..Default::default()
        });
        Self {
            device,
            source,
            pipeline,
            sampler,
        }
    }
    fn dispatch(
        &self,
        census: &worldrunner_render_gpu::census::MemoryCensus,
        encoder: &mut wgpu::CommandEncoder,
        output: &wgpu::Texture,
        settings: EnvironmentPreparation,
        mip: u32,
    ) -> Result<worldrunner_render_gpu::census::Tracked<wgpu::Buffer>, PreparationError> {
        let (group, workgroups, parameters) = self.job(census, output, settings, mip)?;
        let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
            label: Some("environment integration"),
            timestamp_writes: None,
        });
        pass.set_pipeline(&self.pipeline);
        pass.set_bind_group(0, &group, &[]);
        pass.dispatch_workgroups(workgroups[0], workgroups[1], workgroups[2]);
        Ok(parameters)
    }
    /// The bind group and workgroup counts of the dispatch that writes level `mip` of `output`.
    fn job(
        &self,
        census: &worldrunner_render_gpu::census::MemoryCensus,
        output: &wgpu::Texture,
        settings: EnvironmentPreparation,
        mip: u32,
    ) -> Result<
        (
            wgpu::BindGroup,
            [u32; 3],
            worldrunner_render_gpu::census::Tracked<wgpu::Buffer>,
        ),
        PreparationError,
    > {
        let is_lut = mip == settings.mip_count;
        let size = if is_lut {
            settings.lut_size
        } else {
            settings.cube_size >> mip
        };
        let layers = if is_lut { 1 } else { 6 };
        let view = output.create_view(&wgpu::TextureViewDescriptor {
            dimension: Some(wgpu::TextureViewDimension::D2Array),
            base_mip_level: if is_lut { 0 } else { mip },
            mip_level_count: Some(1),
            ..Default::default()
        });
        let roughness = level_roughness(mip, settings.mip_count);
        let bytes = [
            size,
            settings.samples,
            u32::from(is_lut),
            layers,
            roughness.to_bits(),
            settings.convention.shader_options()[0],
            settings.convention.shader_options()[1],
            settings.source_lod_tail - 1,
        ]
        .into_iter()
        .flat_map(u32::to_le_bytes)
        .collect::<Vec<_>>();
        let (group, parameters) = self.bind(census, &view, &bytes)?;
        Ok((
            group,
            [size.div_ceil(8), size.div_ceil(8), layers],
            parameters,
        ))
    }
    fn bind(
        &self,
        census: &worldrunner_render_gpu::census::MemoryCensus,
        view: &wgpu::TextureView,
        bytes: &[u8],
    ) -> Result<
        (
            wgpu::BindGroup,
            worldrunner_render_gpu::census::Tracked<wgpu::Buffer>,
        ),
        PreparationError,
    > {
        let uniform = census.create_buffer_init(
            self.device,
            "environment integration parameters",
            worldrunner_render_gpu::census::ResourceClass::Uniform,
            &wgpu::util::BufferInitDescriptor {
                label: Some("environment integration parameters"),
                contents: bytes,
                usage: wgpu::BufferUsages::UNIFORM,
            },
        )?;
        let group = self.device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("environment integration"),
            layout: &self.pipeline.get_bind_group_layout(0),
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: uniform.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::TextureView(self.source),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: wgpu::BindingResource::Sampler(&self.sampler),
                },
                wgpu::BindGroupEntry {
                    binding: 3,
                    resource: wgpu::BindingResource::TextureView(view),
                },
            ],
        });
        Ok((group, uniform))
    }
}
/// The roughness level `mip` of a `count`-level filtered cube is prefiltered for, before the
/// convention's remap: `mip / (count - 1)`, the inverse of the consumers' `roughness * (count - 1)`.
#[expect(clippy::cast_precision_loss, reason = "at most eleven mip levels")]
pub(crate) fn level_roughness(mip: u32, count: u32) -> f32 {
    if count == 1 {
        0.0
    } else {
        mip as f32 / (count - 1) as f32
    }
}
/// The texture a split-sum table of `size` texels square is integrated into.
pub(crate) fn table_texture(device: &wgpu::Device, size: u32) -> wgpu::Texture {
    device.create_texture(&descriptor(size, 1, 1))
}
/// Stages the integration of the split-sum table for `convention` into `table`, which
/// [`table_texture`] made, in the frame `context` prepares: the job that environment
/// preparation runs for its integrated BRDF, at neutral intensity and with `samples` samples
/// for each texel.
pub(crate) fn stage_table(
    context: &mut worldrunner_render_post::PrepareContext<'_>,
    census: &worldrunner_render_gpu::census::MemoryCensus,
    table: &wgpu::Texture,
    (convention, samples): (worldrunner_render_plan::SceneSpecularConvention, u32),
) -> worldrunner_render_gpu::census::Tracked<wgpu::Buffer> {
    let device = context.device().clone();
    // The table job reads no source; the integration still declares a cube for it.
    let [source, _] = crate::water::receivers::empty_environment(&device);
    let settings = EnvironmentPreparation {
        convention,
        cube_size: 1,
        mip_count: 1,
        lut_size: table.width(),
        samples,
        specular_intensity_micro: 1_000_000,
        source_lod_tail: 1,
    };
    let job = Integration::new(&device, &source, settings.specular_intensity_micro);
    let (group, workgroups, parameters) = job
        .job(census, table, settings, settings.mip_count)
        .expect("BRDF table allocation");
    context.dispatch("environment integration", &job.pipeline, &group, workgroups);
    parameters
}
fn descriptor(size: u32, layers: u32, mips: u32) -> wgpu::TextureDescriptor<'static> {
    wgpu::TextureDescriptor {
        label: Some("prepared environment"),
        size: wgpu::Extent3d {
            width: size,
            height: size,
            depth_or_array_layers: layers,
        },
        mip_level_count: mips,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::Rgba16Float,
        usage: wgpu::TextureUsages::STORAGE_BINDING
            | wgpu::TextureUsages::TEXTURE_BINDING
            | wgpu::TextureUsages::COPY_SRC,
        view_formats: &[],
    }
}

pub fn atmosphere_allocations(
    settings: worldrunner_render_plan::SceneScattering,
) -> Result<AllocationSet, PreparationError> {
    settings
        .validate()
        .map_err(|_| PreparationError::Settings)?;
    Ok(super::scattering::allocations(settings))
}

mod authored_brdf;
#[cfg(test)]
mod tests;
pub use authored_brdf::{AuthoredBrdfTable, BrdfTableAxes, encode_with_authored_brdf};
