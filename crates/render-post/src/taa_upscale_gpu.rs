//! Schedules the temporal reconstruction stage. The shader is `taa_upscale.wgsl` after the shared
//! `taa_common.wgsl` helpers, after the reconstruction stages of `taa_reconstruct_gpu`.
//!
//! It reads the jittered current color at the internal extent `R` and writes the output extent
//! `O`. Its one colour target is the colour history of the frame; the stages after it (tone,
//! exposure metering, bloom) read that history, see [`crate::scene_color`]. With the thin-feature
//! locks on it also writes the lock bank, which is then copied into the lock history; with the
//! locks off (the default) there are no lock passes and no lock resources. There are two colour
//! histories: the pass reads the one the previous frame wrote and writes the other, chosen by a
//! [`crate::history_parity::HistoryParity`], so there is no copy back. The uniform block is a
//! [`crate::TemporalBlock`], the camera block, read by the reconstruction, a
//! [`crate::TemporalCamera`].
use crate::{
    PostError, Stage, StageId, StageSet, StageTarget, chain::Variant,
    history_parity::HistoryParity, taa_mask_gpu, taa_reconstruct_gpu, taa_thin_gpu,
};
use worldrunner_render_gpu::census::{MemoryCensus, ResourceClass, Tracked};

/// Stage names, in execution order. Identities are stable for timing. With locks on, the candidate
/// pass, [`crate::taa_thin_gpu::STAGE`], runs before the first of them and "temporal lock history"
/// follows it. Without locks only the first exists.
pub const STAGES: [&str; 2] = ["temporal upscale", "temporal lock history"];

/// Format of the history, which is also the scene colour the stages after the upscale read, and of
/// the current color it reads.
pub const FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba16Float;

/// A colour history texture "temporal upscale history" at the output extent. A bank holds two,
/// shared by every frame slot like the native history.
pub fn history(
    device: &wgpu::Device,
    census: &MemoryCensus,
    size: [u32; 2],
) -> Result<Tracked<wgpu::Texture>, PostError> {
    texture(
        device,
        census,
        "temporal upscale history",
        size,
        wgpu::TextureUsages::COPY_DST,
    )
}

/// The lock bank "temporal lock bank" at `O`, written next to the history. Frame slots each own one.
/// Per texel: frames left, reference luminance, contrast, unused. Four 16 bit lanes, 8 bytes per
/// texel, because two 16 bit float channels are not a core storage format.
pub fn lock_bank(
    device: &wgpu::Device,
    census: &MemoryCensus,
    size: [u32; 2],
) -> Result<Tracked<wgpu::Texture>, PostError> {
    texture(
        device,
        census,
        "temporal lock bank",
        size,
        wgpu::TextureUsages::empty(),
    )
}

/// The lock history "temporal lock history" at `O`, shared by every frame slot like the colour
/// history.
pub fn lock_history(
    device: &wgpu::Device,
    census: &MemoryCensus,
    size: [u32; 2],
) -> Result<Tracked<wgpu::Texture>, PostError> {
    texture(
        device,
        census,
        "temporal lock history",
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
                format: FORMAT,
                usage: wgpu::TextureUsages::RENDER_ATTACHMENT
                    | wgpu::TextureUsages::TEXTURE_BINDING
                    | wgpu::TextureUsages::COPY_SRC
                    | extra,
                view_formats: &[],
            },
        )
        .map_err(PostError::from)
}

/// Views and buffers one reconstruction reads and writes.
pub struct Inputs<'a> {
    /// Jittered scene color at `R`, [`FORMAT`].
    pub color: &'a wgpu::TextureView,
    /// Object residual of the backward motion in uv units at `R`, [`crate::VELOCITY_FORMAT`].
    pub motion: &'a wgpu::TextureView,
    /// Single-sample device depth at `R`, standard Z.
    pub depth: &'a wgpu::TextureView,
    /// The internal extent `R`.
    pub render: [u32; 2],
    pub uniform: &'a wgpu::Buffer,
    /// A [`crate::TemporalCamera`] block.
    pub camera: &'a wgpu::Buffer,
    /// Two [`history`] textures at `O`. With an even `parity` the pass reads the second and writes
    /// the first; with an odd one it reads the first and writes the second.
    pub history: [&'a wgpu::Texture; 2],
    /// Which history the pass writes, read at encode time.
    pub parity: &'a HistoryParity,
    /// The lock resources, present only when [`locks_enabled`].
    pub locks: Option<LockInputs<'a>>,
    /// The producer mask at `R`, present when the frame targets carry one.
    pub mask: Option<&'a wgpu::TextureView>,
}

/// The textures of the thin-feature lock path.
pub struct LockInputs<'a> {
    /// [`lock_history`] at `O`.
    pub history: &'a wgpu::Texture,
    /// [`lock_bank`] at `O`.
    pub bank: &'a wgpu::Texture,
}

/// What the stages before "temporal upscale" write.
pub struct Outputs {
    pub reconstructed: taa_reconstruct_gpu::Outputs,
    /// The thin-feature candidate field at `R`, present with locks.
    pub candidates: Option<Tracked<wgpu::Texture>>,
    /// The prepared (dilated) mask at `R`, present with a producer mask.
    pub prepared_mask: Option<Tracked<wgpu::Texture>>,
}

/// Appends the stages of [`taa_reconstruct_gpu`], "temporal upscale", which writes the history of
/// this frame from the total motion and the colour history the previous frame wrote. With `inputs.locks`, "temporal create locks" marks thin feature candidates at `R` before the
/// upscale, which then also writes the lock bank, and "temporal lock history" copies the bank into
/// the lock history. With `inputs.mask`, "temporal mask dilate" prepares the mask after the
/// reconstruction. Returns the resources of the stages before the reconstruction, which the
/// caller keeps alive with the set.
pub fn append(
    device: &wgpu::Device,
    census: &MemoryCensus,
    set: &mut StageSet,
    inputs: &Inputs<'_>,
) -> Result<Outputs, PostError> {
    let reconstructed = taa_reconstruct_gpu::append(
        device,
        census,
        set,
        &taa_reconstruct_gpu::Inputs {
            depth: inputs.depth,
            motion: inputs.motion,
            camera: inputs.camera,
            size: inputs.render,
        },
    )?;
    let prepared_mask = match inputs.mask {
        Some(mask) => {
            let (dilate, prepared) = taa_mask_gpu::stage(device, census, mask, inputs.render)?;
            set.stages.push(dilate);
            Some(prepared)
        }
        None => None,
    };
    let candidates = match &inputs.locks {
        Some(_) => {
            let (create_locks, candidates) =
                taa_thin_gpu::stage(device, census, inputs.color, inputs.render)?;
            set.stages.push(create_locks);
            Some(candidates)
        }
        None => None,
    };
    let candidate_view = candidates.as_ref().map(|c| view(c));
    let prepared_view = prepared_mask.as_ref().map(|m| view(m));
    set.stages.push(resolve_stage(
        device,
        census,
        inputs,
        &reconstructed,
        candidate_view.as_ref(),
        prepared_view.as_ref(),
    )?);
    if let Some(locks) = &inputs.locks {
        set.stages.push(Stage::copy_texture(
            StageId::new(STAGES[1], 0),
            locks.bank,
            locks.history,
        ));
    }
    Ok(Outputs {
        reconstructed,
        candidates,
        prepared_mask,
    })
}

fn view(texture: &wgpu::Texture) -> wgpu::TextureView {
    texture.create_view(&wgpu::TextureViewDescriptor::default())
}

/// The "temporal upscale" stage: reads the colour, the colour history, the dilated motion and the
/// confidence and writes the other colour history. With locks it also reads the
/// candidates and the lock history and writes the lock bank. The stage has two variants of bind
/// groups and targets, one pipeline: the history read and the history written swap with the parity.
fn resolve_stage(
    device: &wgpu::Device,
    census: &MemoryCensus,
    inputs: &Inputs<'_>,
    reconstructed: &taa_reconstruct_gpu::Outputs,
    candidates: Option<&wgpu::TextureView>,
    prepared: Option<&wgpu::TextureView>,
) -> Result<Stage, PostError> {
    let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: Some("temporal upscale"),
        source: wgpu::ShaderSource::Wgsl(
            concat!(
                include_str!("hdr_input.wgsl"),
                include_str!("taa_common.wgsl"),
                include_str!("taa_upscale.wgsl")
            )
            .into(),
        ),
    });
    let pipeline = pipeline(
        device,
        &module,
        inputs.history[0].format(),
        inputs.locks.is_some(),
        prepared.is_some(),
    );
    let (motion, confidence) = (view(&reconstructed.motion), view(&reconstructed.confidence));
    let zero_mask_tracked = zero_mask_texture(device, census)?;
    let zero_mask = view(&zero_mask_tracked);
    let lock_history = inputs.locks.as_ref().map(|l| view(l.history));
    let mut fixed = vec![
        (0, inputs.color),
        (2, &motion),
        (4, &confidence),
        (7, prepared.unwrap_or(&zero_mask)),
    ];
    if let (Some(candidates), Some(lock_history)) = (candidates, &lock_history) {
        fixed.push((5, candidates));
        fixed.push((6, lock_history));
    }
    let histories = inputs.history.map(view);
    let bank = inputs.locks.as_ref().map(|locks| view(locks.bank));
    // Variant `odd` writes history `odd` and reads the other one.
    let variant = |odd: usize| {
        let group = bind_group(device, &pipeline, &fixed, &histories[1 - odd], inputs);
        let written = histories[odd].clone();
        let target = match &bank {
            Some(bank) => StageTarget::Pair(written, bank.clone()),
            None => StageTarget::Texture(written),
        };
        (group, target)
    };
    let (even_group, even_target) = variant(0);
    let (odd_group, odd_target) = variant(1);
    Ok(Stage::fullscreen_alternating(
        StageId::new(STAGES[0], 0),
        &pipeline,
        inputs.parity,
        [
            Variant {
                groups: &[&even_group],
                target: even_target,
            },
            Variant {
                groups: &[&odd_group],
                target: odd_target,
            },
        ],
    ))
}

/// The bind group of the upscale: the views that do not change with the parity, the history read
/// at binding 1 and the temporal block at binding 3.
fn bind_group(
    device: &wgpu::Device,
    pipeline: &wgpu::RenderPipeline,
    fixed: &[(u32, &wgpu::TextureView)],
    history: &wgpu::TextureView,
    inputs: &Inputs<'_>,
) -> wgpu::BindGroup {
    let entry = |binding, resource| wgpu::BindGroupEntry { binding, resource };
    let mut entries = vec![
        entry(1, wgpu::BindingResource::TextureView(history)),
        entry(3, inputs.uniform.as_entire_binding()),
    ];
    entries.extend(
        fixed
            .iter()
            .map(|&(binding, view)| entry(binding, wgpu::BindingResource::TextureView(view))),
    );
    device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some(STAGES[0]),
        layout: &pipeline.get_bind_group_layout(0),
        entries: &entries,
    })
}

/// The 1x1 mask a stage without a producer mask binds: zero everywhere, so no texel is reactive.
fn zero_mask_texture(
    device: &wgpu::Device,
    census: &MemoryCensus,
) -> Result<Tracked<wgpu::Texture>, PostError> {
    census
        .create_texture(
            device,
            "temporal zero mask",
            ResourceClass::RenderTarget,
            &wgpu::TextureDescriptor {
                label: Some("temporal zero mask"),
                size: crate::targets::extent([1, 1]),
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: crate::TEMPORAL_MASK_FORMAT,
                usage: wgpu::TextureUsages::TEXTURE_BINDING,
                view_formats: &[],
            },
        )
        .map_err(PostError::from)
}

/// Whether the thin-feature locks run by default. They are off: the lock rules of the
/// coordinator (at least 10% lower ROI error than the path without locks on the designated thin
/// features) were not met in the first measurement, so the plumbing ships and the feature stays
/// off until it is re-measured. See the temporal section of `docs/rendering.md`.
const LOCKS_DEFAULT: bool = false;

#[cfg(test)]
thread_local! {
    static LOCKING: std::cell::Cell<bool> = const { std::cell::Cell::new(LOCKS_DEFAULT) };
}

/// Whether the lock passes and resources exist: [`LOCKS_DEFAULT`] in production. Off means no
/// "temporal create locks", no "temporal lock history", no lock bank and no lock memory.
pub(crate) fn locks_enabled() -> bool {
    #[cfg(test)]
    let on = LOCKING.with(std::cell::Cell::get);
    #[cfg(not(test))]
    let on = LOCKS_DEFAULT;
    on
}

/// While alive, stages built on this thread run with the thin-feature locks off: the path of PR 4.
/// A test measures it next to the lock path on the same device.
#[cfg(test)]
pub(crate) struct WithoutLocks;

#[cfg(test)]
impl WithoutLocks {
    pub(crate) fn new() -> Self {
        LOCKING.with(|d| d.set(false));
        Self
    }
}

#[cfg(test)]
impl Drop for WithoutLocks {
    fn drop(&mut self) {
        LOCKING.with(|d| d.set(LOCKS_DEFAULT));
    }
}

/// While alive, stages built on this thread run with the thin-feature locks on.
#[cfg(test)]
pub(crate) struct WithLocks;

#[cfg(test)]
impl WithLocks {
    pub(crate) fn new() -> Self {
        LOCKING.with(|d| d.set(true));
        Self
    }
}

#[cfg(test)]
impl Drop for WithLocks {
    fn drop(&mut self) {
        LOCKING.with(|d| d.set(LOCKS_DEFAULT));
    }
}

/// The unlocked pipeline has the history as its only target and binds no lock texture. The locked
/// one adds the lock bank and sets the shader's `locks` override, which gates its lock branches.
/// The two targets are 16 bytes per sample, below the 32 byte limit of the colour attachments. `masks` says whether the bound mask is real.
fn pipeline(
    device: &wgpu::Device,
    module: &wgpu::ShaderModule,
    history_format: wgpu::TextureFormat,
    locks: bool,
    masks: bool,
) -> wgpu::RenderPipeline {
    let masks = ("masks", f64::from(u8::from(masks)));
    let (entry_point, overrides, targets) = if locks {
        (
            "taa_upscale",
            [("locks", 1.0), masks],
            vec![Some(history_format.into()), Some(FORMAT.into())],
        )
    } else {
        (
            "taa_upscale_unlocked",
            [("locks", 0.0), masks],
            vec![Some(history_format.into())],
        )
    };
    crate::fullscreen_pipeline::build(
        device,
        module,
        "taa_upscale",
        entry_point,
        &overrides,
        &targets,
    )
}
