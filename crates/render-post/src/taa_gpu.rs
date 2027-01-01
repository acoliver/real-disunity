//! Schedules the TAA resolve and history passes. The shader is `taa.wgsl` after the shared
//! `taa_common.wgsl` helpers.
use crate::{PostError, Stage, StageId, StageSet, StageTarget, TaaSettings};
use worldrunner_render_gpu::census::{MemoryCensus, ResourceClass, Tracked};

/// Stage names, in execution order. Identities are stable for timing.
pub const STAGES: [&str; 3] = ["taa resolve", "taa history", "taa depth history"];

/// Format of the resolve output and of the history texture.
pub const FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba16Float;

/// Format of the linear-depth output and of the depth history.
pub const DEPTH_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::R32Float;

/// The two textures a resolve needs besides its inputs.
#[cfg(test)]
pub struct Targets {
    pub output: Tracked<wgpu::Texture>,
    pub history: Tracked<wgpu::Texture>,
    pub depth_output: Tracked<wgpu::Texture>,
    pub depth_history: Tracked<wgpu::Texture>,
}

/// Allocates the resolve output "taa output" and the history "taa history", both
/// `Rgba16Float` at `size`. The output is rendered to, sampled and copied from. The history is
/// the destination of the copy-back (`COPY_DST`) and may also be written by the host.
#[cfg(test)]
pub fn allocate(
    device: &wgpu::Device,
    census: &MemoryCensus,
    size: [u32; 2],
) -> Result<Targets, PostError> {
    Ok(Targets {
        output: output(device, census, size)?,
        history: history(device, census, size)?,
        depth_output: depth_output(device, census, size)?,
        depth_history: depth_history(device, census, size)?,
    })
}

/// The resolve output texture "taa output". Frame slots each own one.
pub fn output(
    device: &wgpu::Device,
    census: &MemoryCensus,
    size: [u32; 2],
) -> Result<Tracked<wgpu::Texture>, PostError> {
    texture(
        device,
        census,
        "taa output",
        size,
        wgpu::TextureUsages::empty(),
    )
}

/// The history texture "taa history". One is shared by every frame slot of a size.
pub fn history(
    device: &wgpu::Device,
    census: &MemoryCensus,
    size: [u32; 2],
) -> Result<Tracked<wgpu::Texture>, PostError> {
    texture(
        device,
        census,
        "taa history",
        size,
        wgpu::TextureUsages::COPY_DST,
    )
}

/// The linear-depth output "taa depth output", the second target of the resolve. Frame slots
/// each own one.
pub fn depth_output(
    device: &wgpu::Device,
    census: &MemoryCensus,
    size: [u32; 2],
) -> Result<Tracked<wgpu::Texture>, PostError> {
    format_texture(
        device,
        census,
        "taa depth output",
        DEPTH_FORMAT,
        size,
        wgpu::TextureUsages::empty(),
    )
}

/// The depth history "taa depth history", the linear view depth of the previous frame's
/// closest-depth texels. One is shared by every frame slot of a size, like [`history`].
pub fn depth_history(
    device: &wgpu::Device,
    census: &MemoryCensus,
    size: [u32; 2],
) -> Result<Tracked<wgpu::Texture>, PostError> {
    format_texture(
        device,
        census,
        "taa depth history",
        DEPTH_FORMAT,
        size,
        wgpu::TextureUsages::COPY_DST,
    )
}

fn texture(
    device: &wgpu::Device,
    census: &MemoryCensus,
    label: &str,
    size: [u32; 2],
    extra: wgpu::TextureUsages,
) -> Result<Tracked<wgpu::Texture>, PostError> {
    format_texture(device, census, label, FORMAT, size, extra)
}

fn format_texture(
    device: &wgpu::Device,
    census: &MemoryCensus,
    label: &str,
    format: wgpu::TextureFormat,
    size: [u32; 2],
    extra: wgpu::TextureUsages,
) -> Result<Tracked<wgpu::Texture>, PostError> {
    census
        .create_texture(
            device,
            label,
            ResourceClass::RenderTarget,
            &wgpu::TextureDescriptor {
                label: Some(label),
                size: crate::targets::extent(size),
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format,
                usage: wgpu::TextureUsages::RENDER_ATTACHMENT
                    | wgpu::TextureUsages::TEXTURE_BINDING
                    | wgpu::TextureUsages::COPY_SRC
                    | extra,
                view_formats: &[],
            },
        )
        .map_err(PostError::from)
}

/// Format of the object-motion residual texture a resolve reads.
pub const VELOCITY_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rg16Float;

/// Views and buffers one resolve reads and writes.
pub struct Inputs<'a> {
    pub color: &'a wgpu::TextureView,
    pub depth: &'a wgpu::TextureView,
    /// Sample count of `depth`: 1 for a `texture_depth_2d`, more for a multisampled one.
    pub depth_samples: u32,
    /// Object-motion residual, `Rg16Float` (see `taa.wgsl`). `None` binds a zero texture, so
    /// the resolve uses camera reprojection alone.
    pub velocity: Option<&'a wgpu::TextureView>,
    /// Sample count of `velocity`; it must equal `depth_samples` (the winning depth sample
    /// selects the velocity sample). Ignored when `velocity` is `None`.
    pub velocity_samples: u32,
    pub uniform: &'a wgpu::Buffer,
    pub history: &'a wgpu::Texture,
    pub output: &'a wgpu::Texture,
    /// [`DEPTH_FORMAT`] linear depth of the previous frame, read by the disocclusion test.
    pub depth_history: &'a wgpu::Texture,
    /// [`DEPTH_FORMAT`] second target of the resolve, copied into `depth_history` afterwards.
    pub depth_output: &'a wgpu::Texture,
}

/// Appends "taa resolve", which reads `inputs` and writes `inputs.output` and
/// `inputs.depth_output`, then "taa history" and "taa depth history", texture copies of the two
/// outputs into `inputs.history` and `inputs.depth_history`. A depth texture cannot be copied
/// instead: the frame depth may be multisampled and has no `COPY_SRC` guarantee. One history texture plus a copy-back
/// keeps the bind groups static and independent of which frame slot runs, which stage sets that
/// are built once per frame slot need. A copy is cheaper than the fullscreen pass it replaces.
///
/// `color` is scene-referred color a `textureLoad` reads, `depth` the single-sample device
/// depth of the same frame. Both are at the extent of `output` and `history`, which are
/// [`FORMAT`] textures made by [`allocate`]. The uniform block is a [`crate::TaaUniform`].
/// A `depth` with `depth_samples` above 1 is a multisampled depth texture; the resolve then
/// takes the smallest depth over the samples of each texel. That case has its own shader
/// module, pipeline and layout.
pub fn append(
    device: &wgpu::Device,
    census: &MemoryCensus,
    set: &mut StageSet,
    inputs: &Inputs<'_>,
    settings: TaaSettings,
) -> Result<(), PostError> {
    append_resolve(device, census, set, inputs, settings, FORMAT)?;
    set.stages.push(Stage::copy_texture(
        StageId::new(STAGES[1], 0),
        inputs.output,
        inputs.history,
    ));
    set.stages.push(Stage::copy_texture(
        StageId::new(STAGES[2], 0),
        inputs.depth_output,
        inputs.depth_history,
    ));
    Ok(())
}

// The resolve stage alone also lets the HDR regression observe the fragment's output before
// the attachment converts it to half float.
pub(super) fn append_resolve(
    device: &wgpu::Device,
    census: &MemoryCensus,
    set: &mut StageSet,
    inputs: &Inputs<'_>,
    settings: TaaSettings,
    format: wgpu::TextureFormat,
) -> Result<(), PostError> {
    let history = inputs
        .history
        .create_view(&wgpu::TextureViewDescriptor::default());
    let output = inputs
        .output
        .create_view(&wgpu::TextureViewDescriptor::default());
    let depth_output = inputs
        .depth_output
        .create_view(&wgpu::TextureViewDescriptor::default());
    let depth_history = inputs
        .depth_history
        .create_view(&wgpu::TextureViewDescriptor::default());
    let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: Some("TAA resolve"),
        source: wgpu::ShaderSource::Wgsl(shader(inputs.depth_samples > 1).into()),
    });
    let constants = [
        ("HISTORY_WEIGHT", f64::from(settings.history_weight)),
        ("CLIP_SCALE", f64::from(settings.clip_scale)),
        ("SAMPLES", f64::from(inputs.depth_samples.max(1))),
    ];
    let resolve = crate::fullscreen_pipeline::build(
        device,
        &module,
        "taa_resolve",
        "taa_resolve",
        &constants,
        &[Some(format.into()), Some(DEPTH_FORMAT.into())],
    );
    let velocity = velocity_view(device, census, set, inputs)?;
    let sampler = history_sampler(device);
    let resolve_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some(STAGES[0]),
        layout: &resolve.get_bind_group_layout(0),
        entries: &[
            entry(0, wgpu::BindingResource::TextureView(inputs.color)),
            entry(1, wgpu::BindingResource::TextureView(inputs.depth)),
            entry(2, wgpu::BindingResource::TextureView(&history)),
            entry(3, wgpu::BindingResource::Sampler(&sampler)),
            entry(4, inputs.uniform.as_entire_binding()),
            entry(5, wgpu::BindingResource::TextureView(&velocity)),
            entry(6, wgpu::BindingResource::TextureView(&depth_history)),
        ],
    });
    set.stages.push(Stage::fullscreen(
        StageId::new(STAGES[0], 0),
        &resolve,
        &[&resolve_group],
        StageTarget::Pair(output, depth_output),
    ));
    Ok(())
}

/// The residual view of `inputs`, or a zero texture when the host has none.
fn velocity_view(
    device: &wgpu::Device,
    census: &MemoryCensus,
    set: &mut StageSet,
    inputs: &Inputs<'_>,
) -> Result<wgpu::TextureView, PostError> {
    let samples = inputs.depth_samples.max(1);
    if let Some(view) = inputs.velocity {
        assert_eq!(
            inputs.velocity_samples, samples,
            "velocity and depth must have the same sample count"
        );
        return Ok(view.clone());
    }
    let zero = zero_velocity(device, census, samples)?;
    let view = zero.create_view(&wgpu::TextureViewDescriptor::default());
    set.resources.fallbacks.push(zero);
    Ok(view)
}

fn history_sampler(device: &wgpu::Device) -> wgpu::Sampler {
    device.create_sampler(&wgpu::SamplerDescriptor {
        label: Some("TAA history"),
        mag_filter: wgpu::FilterMode::Linear,
        min_filter: wgpu::FilterMode::Linear,
        ..Default::default()
    })
}

/// The residual a resolve reads when the host has none: one `Rg16Float` texel, zero from
/// creation, with `samples` samples so that it matches the module's `velocity` binding.
fn zero_velocity(
    device: &wgpu::Device,
    census: &MemoryCensus,
    samples: u32,
) -> Result<Tracked<wgpu::Texture>, PostError> {
    let extra = if samples > 1 {
        wgpu::TextureUsages::RENDER_ATTACHMENT
    } else {
        wgpu::TextureUsages::empty()
    };
    census
        .create_texture(
            device,
            "taa zero velocity",
            ResourceClass::RenderTarget,
            &wgpu::TextureDescriptor {
                label: Some("taa zero velocity"),
                size: crate::targets::extent([1, 1]),
                mip_level_count: 1,
                sample_count: samples,
                dimension: wgpu::TextureDimension::D2,
                format: VELOCITY_FORMAT,
                usage: wgpu::TextureUsages::TEXTURE_BINDING | extra,
                view_formats: &[],
            },
        )
        .map_err(PostError::from)
}

/// The shader source. The multisampled build differs only in the types of the `depth` and
/// `velocity` bindings.
fn shader(multisampled: bool) -> String {
    let source = concat!(
        include_str!("hdr_input.wgsl"),
        include_str!("taa_common.wgsl"),
        include_str!("taa.wgsl")
    );
    if multisampled {
        source
            .replace(DEPTH_BINDING, MULTISAMPLED_DEPTH_BINDING)
            .replace(VELOCITY_BINDING, MULTISAMPLED_VELOCITY_BINDING)
    } else {
        source.to_owned()
    }
}

const DEPTH_BINDING: &str = "var depth: texture_depth_2d;";
const MULTISAMPLED_DEPTH_BINDING: &str = "var depth: texture_depth_multisampled_2d;";
const VELOCITY_BINDING: &str = "var velocity: texture_2d<f32>;";
const MULTISAMPLED_VELOCITY_BINDING: &str = "var velocity: texture_multisampled_2d<f32>;";

fn entry(binding: u32, resource: wgpu::BindingResource<'_>) -> wgpu::BindGroupEntry<'_> {
    wgpu::BindGroupEntry { binding, resource }
}
