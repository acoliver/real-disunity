//! Compute kernels for copying and reducing one level of a declared game target.
use super::{GameLevel, GameResourceError, GameTargets, LevelAccess, PageWrite};
use thiserror::Error;
use worldrunner_render_post::{FrameError, PrepareContext, PreparedAccess, ResourceRef};
use worldrunner_render_program::binding::{BindingSource, EngineSemantic};
use worldrunner_render_program::module::{
    StageDeclarations, StageKind, StageModule, StageProgram, StageSource,
};
use worldrunner_render_program::runtime::{ComputeProgram, ImportedDispatch, ProgramRuntime};

const GROUP: u32 = 8;
const WGSL: &str = r"
@group(0) @binding(0) var source: texture_2d<f32>;
@group(0) @binding(1) var destination: texture_storage_2d<rgba8unorm, write>;
fn decode(c: vec4<f32>) -> vec4<f32> {
    let v = c.rgb;
    let lo = v / 12.92;
    let hi = pow((v + vec3<f32>(0.055)) / 1.055, vec3<f32>(2.4));
    return vec4<f32>(select(hi, lo, v <= vec3<f32>(0.04045)), c.a);
}
fn encode(c: vec4<f32>) -> vec4<f32> {
    let v = clamp(c.rgb, vec3<f32>(0.0), vec3<f32>(1.0));
    let lo = v * 12.92;
    let hi = 1.055 * pow(v, vec3<f32>(1.0 / 2.4)) - 0.055;
    return vec4<f32>(select(hi, lo, v <= vec3<f32>(0.0031308)), c.a);
}
fn average(p: vec2<i32>, srgb: bool) -> vec4<f32> {
    let limit = vec2<i32>(textureDimensions(source)) - vec2<i32>(1);
    let q = p * 2;
    let a = textureLoad(source, min(q + vec2<i32>(0, 0), limit), 0);
    let b = textureLoad(source, min(q + vec2<i32>(0, 1), limit), 0);
    let c = textureLoad(source, min(q + vec2<i32>(1, 0), limit), 0);
    let d = textureLoad(source, min(q + vec2<i32>(1, 1), limit), 0);
    if srgb { return (decode(a) + decode(b) + decode(c) + decode(d)) / 4.0; }
    return (a + b + c + d) / 4.0;
}
@compute @workgroup_size(8, 8, 1)
fn copy_linear(@builtin(global_invocation_id) id: vec3<u32>) {
    if all(id.xy < textureDimensions(destination)) { textureStore(destination, vec2<i32>(id.xy), textureLoad(source, vec2<i32>(id.xy), 0)); }
}
@compute @workgroup_size(8, 8, 1)
fn copy_srgb(@builtin(global_invocation_id) id: vec3<u32>) {
    if all(id.xy < textureDimensions(destination)) { textureStore(destination, vec2<i32>(id.xy), encode(textureLoad(source, vec2<i32>(id.xy), 0))); }
}
@compute @workgroup_size(8, 8, 1)
fn average_linear(@builtin(global_invocation_id) id: vec3<u32>) {
    if all(id.xy < textureDimensions(destination)) { textureStore(destination, vec2<i32>(id.xy), average(vec2<i32>(id.xy), false)); }
}
@compute @workgroup_size(8, 8, 1)
fn average_srgb(@builtin(global_invocation_id) id: vec3<u32>) {
    if all(id.xy < textureDimensions(destination)) { textureStore(destination, vec2<i32>(id.xy), encode(average(vec2<i32>(id.xy), true))); }
}
";

/// The four operations supported by [`LevelReducer`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ReduceKernel {
    CopyLinear,
    CopySrgb,
    AverageLinear,
    AverageSrgb,
}

impl ReduceKernel {
    fn entry(self) -> &'static str {
        match self {
            Self::CopyLinear => "copy_linear",
            Self::CopySrgb => "copy_srgb",
            Self::AverageLinear => "average_linear",
            Self::AverageSrgb => "average_srgb",
        }
    }

    fn index(self) -> usize {
        match self {
            Self::CopyLinear => 0,
            Self::CopySrgb => 1,
            Self::AverageLinear => 2,
            Self::AverageSrgb => 3,
        }
    }
}

/// The exact declared subresource written by one reducer dispatch.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ReducedLevel {
    pub target: &'static str,
    pub level: GameLevel,
}

impl From<ReducedLevel> for PageWrite {
    fn from(reduced: ReducedLevel) -> Self {
        Self {
            target: reduced.target,
            layer: reduced.level.layer,
            mip: reduced.level.mip,
        }
    }
}

/// One source/destination pair and operation for [`LevelReducer::reduce`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ReduceRequest {
    pub source_target: &'static str,
    pub source: GameLevel,
    pub destination_target: &'static str,
    pub destination: GameLevel,
    pub kernel: ReduceKernel,
}

/// A rejected reducer operation, with the target named for target-specific failures.
#[derive(Debug, Error)]
pub enum LevelReducerError {
    #[error("target {target} must use Rgba8Unorm, got {format:?}")]
    DestinationFormat {
        target: &'static str,
        format: wgpu::TextureFormat,
    },
    #[error("target {target} average destination must not be mip 0")]
    AverageMipZero { target: &'static str },
    #[error("source target {target} uses an sRGB format that would be decoded twice")]
    SrgbSource { target: &'static str },
    #[error("target {target} does not contain level {level:?}")]
    LevelOutsideTarget {
        target: &'static str,
        level: GameLevel,
    },
    #[error(
        "average from {from:?} to {destination:?} of target {target} must advance exactly one mip"
    )]
    AverageMipOrder {
        target: &'static str,
        from: GameLevel,
        destination: GameLevel,
    },
    #[error("target {target} source and destination extents do not match the operation")]
    ExtentMismatch { target: &'static str },
    #[error(
        "source level {from:?} of target {target} was not written in this or an earlier submitted frame"
    )]
    MissingSource {
        target: &'static str,
        from: GameLevel,
    },
    #[error(
        "source level {from:?} of target {target} must be staged before destination {destination:?}"
    )]
    UnstagedSource {
        target: &'static str,
        from: GameLevel,
        destination: GameLevel,
    },
    #[error(transparent)]
    Program(#[from] worldrunner_render_program::error::ProgramError),
    #[error(transparent)]
    Frame(#[from] FrameError),
    #[error(transparent)]
    Resource(#[from] GameResourceError),
}

/// Reusable level-copy and 2x2-average programs built on a game's program runtime.
///
/// The game plans every destination level as a write with `GameTargets::plan_prepared`. A source
/// this frame produces is planned as a write too, and staged before the reduction. A source an
/// earlier submitted frame left is planned as a read.
pub struct LevelReducer {
    programs: [ComputeProgram; 4],
}

impl LevelReducer {
    /// Compiles all four reducer kernels once on `runtime`.
    pub fn build(
        runtime: &ProgramRuntime,
    ) -> Result<Self, worldrunner_render_program::error::ProgramError> {
        let [copy_linear, copy_srgb, average_linear, average_srgb] = [
            ReduceKernel::CopyLinear,
            ReduceKernel::CopySrgb,
            ReduceKernel::AverageLinear,
            ReduceKernel::AverageSrgb,
        ]
        .map(|kernel| stage(kernel).and_then(|stage| runtime.compute_program(&stage)));
        Ok(Self {
            programs: [copy_linear?, copy_srgb?, average_linear?, average_srgb?],
        })
    }

    /// Stages a copy or average and returns the exact target level written.
    pub fn reduce(
        &self,
        runtime: &mut ProgramRuntime,
        context: &mut PrepareContext<'_>,
        targets: &GameTargets,
        request: ReduceRequest,
    ) -> Result<ReducedLevel, LevelReducerError> {
        let reads = validate_operation(targets, context, request)?;
        self.stage(runtime, context, targets, request, &reads)
    }

    fn stage(
        &self,
        runtime: &mut ProgramRuntime,
        context: &mut PrepareContext<'_>,
        targets: &GameTargets,
        request: ReduceRequest,
        reads: &[ResourceRef],
    ) -> Result<ReducedLevel, LevelReducerError> {
        let kernel = request.kernel;
        let source = targets.import_level(
            request.source_target,
            EngineSemantic::named("level.source"),
            request.source,
            LevelAccess::Sampled,
        )?;
        let destination = targets.import_level(
            request.destination_target,
            EngineSemantic::named("level.destination"),
            request.destination,
            LevelAccess::Storage,
        )?;
        let texture = targets.texture(request.destination_target)?;
        let extent = level_extent(&texture, request.destination.mip);
        let dispatch = runtime.prepare_imported_dispatch(&ImportedDispatch {
            program: &self.programs[kernel.index()],
            bindings: &[],
            imports: &[source, destination],
            groups: [extent[0].div_ceil(GROUP), extent[1].div_ceil(GROUP), 1],
            owners: &[],
        })?;
        let write = resource(request.destination_target, request.destination);
        context.record_prepared(
            kernel.entry(),
            PreparedAccess {
                reads,
                writes: &[write],
            },
            Box::new(dispatch),
        )?;
        Ok(ReducedLevel {
            target: request.destination_target,
            level: request.destination,
        })
    }
}

fn stage(
    kernel: ReduceKernel,
) -> Result<StageProgram, worldrunner_render_program::error::ProgramError> {
    let module = StageModule {
        source: StageSource::Wgsl(WGSL.into()),
        entry_point: kernel.entry().to_owned(),
        kind: StageKind::Compute,
    };
    let reflected = StageProgram::new(module, StageDeclarations::default())?
        .with_reflected_resources(|name, kind| {
            let semantic = match name {
                "source" => "level.source",
                "destination" => "level.destination",
                other => return Err(format!("unexpected reducer resource {other}")),
            };
            Ok((BindingSource::Engine(EngineSemantic::named(semantic)), kind))
        })?;
    Ok(reflected)
}

fn resource(name: &'static str, level: GameLevel) -> ResourceRef {
    ResourceRef {
        name,
        version: 0,
        mip: level.mip,
        layer: level.layer,
    }
}

fn validate_operation(
    targets: &GameTargets,
    context: &PrepareContext<'_>,
    request: ReduceRequest,
) -> Result<Vec<ResourceRef>, LevelReducerError> {
    let destination = targets.texture(request.destination_target)?;
    validate_level(
        request.destination_target,
        request.destination,
        &destination,
    )?;
    if destination.format() != wgpu::TextureFormat::Rgba8Unorm {
        return Err(LevelReducerError::DestinationFormat {
            target: request.destination_target,
            format: destination.format(),
        });
    }
    let average = matches!(
        request.kernel,
        ReduceKernel::AverageLinear | ReduceKernel::AverageSrgb
    );
    if average && request.destination.mip == 0 {
        return Err(LevelReducerError::AverageMipZero {
            target: request.destination_target,
        });
    }
    let source = targets.texture(request.source_target)?;
    validate_level(request.source_target, request.source, &source)?;
    if request.kernel == ReduceKernel::AverageSrgb && source.format().is_srgb() {
        return Err(LevelReducerError::SrgbSource {
            target: request.source_target,
        });
    }
    if average && request.source.mip.checked_add(1) != Some(request.destination.mip) {
        return Err(LevelReducerError::AverageMipOrder {
            target: request.source_target,
            from: request.source,
            destination: request.destination,
        });
    }
    validate_extents(targets, request, average)?;
    source_access(targets, context, request)
}

fn source_access(
    targets: &GameTargets,
    context: &PrepareContext<'_>,
    request: ReduceRequest,
) -> Result<Vec<ResourceRef>, LevelReducerError> {
    let source_ref = resource(request.source_target, request.source);
    let planned = context
        .prepared_views()
        .any(|view| view.resource() == source_ref);
    if planned && !context.prepared_contains(source_ref) {
        return Err(LevelReducerError::UnstagedSource {
            target: request.source_target,
            from: request.source,
            destination: request.destination,
        });
    }
    if context.prepared_contains(source_ref) {
        Ok(Vec::new())
    } else if targets.is_mip_written(
        request.source_target,
        request.source.layer,
        request.source.mip,
    ) {
        Ok(vec![source_ref])
    } else {
        Err(LevelReducerError::MissingSource {
            target: request.source_target,
            from: request.source,
        })
    }
}

fn validate_extents(
    targets: &GameTargets,
    request: ReduceRequest,
    average: bool,
) -> Result<(), LevelReducerError> {
    let source = targets.texture(request.source_target)?;
    let destination = targets.texture(request.destination_target)?;
    let source_extent = level_extent(&source, request.source.mip);
    let destination_extent = level_extent(&destination, request.destination.mip);
    let expected = if average {
        [(source_extent[0] / 2).max(1), (source_extent[1] / 2).max(1)]
    } else {
        source_extent
    };
    if destination_extent != expected {
        return Err(LevelReducerError::ExtentMismatch {
            target: request.destination_target,
        });
    }
    Ok(())
}

fn level_extent(texture: &wgpu::Texture, mip: u32) -> [u32; 2] {
    let size = texture.size();
    [(size.width >> mip).max(1), (size.height >> mip).max(1)]
}

fn validate_level(
    target: &'static str,
    level: GameLevel,
    texture: &wgpu::Texture,
) -> Result<(), LevelReducerError> {
    if level.mip >= texture.mip_level_count() || level.layer >= texture.depth_or_array_layers() {
        return Err(LevelReducerError::LevelOutsideTarget { target, level });
    }
    Ok(())
}

#[cfg(test)]
#[path = "level_reducer_tests.rs"]
mod tests;
