//! The opaque colour snapshot reduced by a 2x2 box mean.
//!
//! A game pass placed at `GamePlace::AfterOpaqueSnapshots` declares one colour-snapshot read
//! and one `Rgba16Float` destination. The producer reads the frame's resolved snapshot once,
//! sums its four texels in top-left, top-right, bottom-left, bottom-right order, clamping each
//! coordinate to the last source texel, multiplies by 0.25 and writes alpha 1. Every output
//! pixel of a 2x2 block gets that mean, so odd edges repeat the last row or column. The CPU
//! rule in [`box_mean`] is the reference the shader implements; the GPU integration test
//! compares the two channel by channel.
use super::engine::FULLSCREEN_TRIANGLE_WGSL;
use super::pass_target::PassTarget;
use super::plan::{ColorOutput, GamePassSpec};
use super::prepared_draw::GameDraw;
use super::registry::GameBuild;
use super::snapshots::{FrameSnapshotHandle, SnapshotImage, SnapshotReads};
use super::targets::{TargetDeclaration, TargetExtent};
use crate::shader::rewrite::ShaderRewrite;
use std::sync::Arc;
use worldrunner_render_post::{FrameError, GamePlace, PassEntry, PrepareContext};
use worldrunner_render_program::binding::{
    BindingAddress, BindingSource, EngineSemantic, ResourceBinding, ResourceKind, ResourceLayout,
};
use worldrunner_render_program::module::{
    StageDeclarations, StageKind, StageModule, StageProgram, StageSource,
};
use worldrunner_render_program::runtime::{ExternalSet, GraphicsProgram, Import, ProgramRuntime};
use worldrunner_render_program::state::RasterState;

/// The destination of the box copy: a single-layer, single-mip target.
#[derive(Clone)]
pub struct BoxCopyDestination {
    pub declaration: TargetDeclaration,
    pub extent: [u32; 2],
    source_extent: [u32; 2],
}

impl BoxCopyDestination {
    pub fn color_output(&self) -> ColorOutput {
        ColorOutput::Target(self.declaration.layer(0))
    }

    pub fn layer(&self) -> worldrunner_render_post::ResourceRef {
        self.declaration.layer(0)
    }
}

/// The 2x2 box mean of `source`, with the destination extent of `destination`: the CPU
/// reference for the shader. A destination smaller than the source starts at twice its own
/// coordinate; a destination of the source extent replicates each block mean, so its texel
/// starts at twice the block `x / 2, y / 2`. Either way it sums the four texels in top-left,
/// top-right, bottom-left, bottom-right order clamping each axis to the last source texel,
/// and scales the RGB sum by 0.25, writing alpha 1.
pub fn box_mean(
    source: &[[f32; 4]],
    source_extent: [u32; 2],
    destination: [u32; 2],
) -> Vec<[f32; 4]> {
    let (width, height) = (source_extent[0] as usize, source_extent[1] as usize);
    let texel = |x: usize, y: usize| source[(y.min(height - 1)) * width + x.min(width - 1)];
    let mut out = Vec::with_capacity((destination[0] * destination[1]) as usize);
    for y in 0..destination[1] as usize {
        for x in 0..destination[0] as usize {
            // A destination of the source extent replicates each block mean: its texel
            // belongs to block `x / 2, y / 2`. A destination smaller than the source reads
            // its own texel as the block origin. The two cases differ only by whether the
            // destination axis already counts blocks.
            let replicate = destination == source_extent;
            let origin = if replicate {
                (2 * (x / 2), 2 * (y / 2))
            } else {
                (2 * x, 2 * y)
            };
            let mut rgb = [0.0f32; 3];
            for (du, dv) in [(0, 0), (1, 0), (0, 1), (1, 1)] {
                let sample = texel(origin.0 + du, origin.1 + dv);
                for channel in 0..3 {
                    rgb[channel] += sample[channel];
                }
            }
            out.push([rgb[0] * 0.25, rgb[1] * 0.25, rgb[2] * 0.25, 1.0]);
        }
    }
    out
}

/// The replicated full-frame grid of a box reduction: every 2x2 block of the frame holds the
/// block's mean, so linear sampling at pixel centres of the frame grid reproduces the sampled
/// block mean instead of the half-size grid's blend.
pub fn replicated_grid(source: &[[f32; 4]], source_extent: [u32; 2]) -> Vec<[f32; 4]> {
    let half = [source_extent[0].div_ceil(2), source_extent[1].div_ceil(2)];
    let means = box_mean(source, source_extent, half);
    let mut grid = Vec::with_capacity((source_extent[0] * source_extent[1]) as usize);
    for y in 0..source_extent[1] as usize {
        for x in 0..source_extent[0] as usize {
            grid.push(means[(y / 2) * half[0] as usize + x / 2]);
        }
    }
    grid
}

/// The destination extent a box copy of a frame of `frame` resolves to, for the two extents
/// the producer supports.
pub fn output_extent(extent: TargetExtent, frame: [u32; 2]) -> Option<[u32; 2]> {
    match extent {
        TargetExtent::HalfFrame => Some([frame[0].div_ceil(2), frame[1].div_ceil(2)]),
        TargetExtent::Frame => Some(frame),
        TargetExtent::Fixed(_) => None,
    }
}

/// Whether an `R32Float` device-depth texture binds to a filterable binding on a device with
/// `features`: wgpu filters 32-bit float textures only with `FLOAT32_FILTERABLE`.
pub fn device_depth_filterable(features: wgpu::Features) -> bool {
    features.contains(wgpu::Features::FLOAT32_FILTERABLE)
}

#[derive(Clone)]
pub struct OpaqueBoxCopy {
    program: GraphicsProgram,
    draw: Arc<std::sync::Mutex<GameDraw>>,
    destination: BoxCopyDestination,
    source_origin: u32,
    snapshots: FrameSnapshotHandle,
    entry: PassEntry,
}

impl OpaqueBoxCopy {
    pub fn new(
        build: &GameBuild<'_>,
        spec: &GamePassSpec,
        declaration: &TargetDeclaration,
    ) -> Result<Self, FrameError> {
        let extent = validate(build, spec, declaration)?;
        let mut runtime = build.resources.runtime();
        let (program, external) = build_program(&mut runtime, declaration)?;
        drop(runtime);
        let draw = GameDraw::fullscreen(
            "opaque box copy",
            build.resources.clone(),
            program.clone(),
            external,
            Vec::new(),
        )?
        .reading(vec![(
            EngineSemantic::named("opaque box copy source"),
            worldrunner_render_post::ResourceRef::new("opaque snapshot color"),
        )])?;
        Ok(Self {
            program,
            draw: Arc::new(std::sync::Mutex::new(draw)),
            destination: BoxCopyDestination {
                declaration: declaration.clone(),
                extent,
                source_extent: build.frame.size,
            },
            source_origin: if matches!(declaration.extent, TargetExtent::HalfFrame) {
                2
            } else {
                1
            },
            snapshots: build.snapshots.clone(),
            entry: spec.entry(),
        })
    }

    pub fn destination(&self) -> &BoxCopyDestination {
        &self.destination
    }

    pub fn source_origin(&self) -> u32 {
        self.source_origin
    }

    pub fn program(&self) -> &GraphicsProgram {
        &self.program
    }

    /// Prepares the box copy into the entry `new` validated, reading the colour
    /// snapshot of the frame being prepared, as a ready draw for a draw feature.
    pub fn prepare(
        &self,
        context: &PrepareContext<'_>,
        entry: PassEntry,
    ) -> Result<super::prepared_draw::ReadyDraw, FrameError> {
        let lent = self.snapshots.current()?;
        let source = lent.color.as_ref().ok_or(FrameError::FeaturePreparation {
            feature: "opaque box copy",
            reason: "the frame lent no colour snapshot".to_owned(),
        })?;
        let target = PassTarget::of(context, entry)?;
        check_live(context, &target, &self.destination, source, self.entry)?;
        let raster = RasterState {
            cull: None,
            front_face: wgpu::FrontFace::Ccw,
            alpha_to_coverage: false,
        };
        let state = target.render_state(raster);
        let import = Import::texture(
            EngineSemantic::named("opaque box copy source"),
            source.texture.clone(),
            source.view.clone(),
        );
        self.draw
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .prepare(context, entry, &state, &[import])
    }
}

fn refuse(reason: impl Into<String>) -> FrameError {
    FrameError::FeaturePreparation {
        feature: "opaque box copy",
        reason: reason.into(),
    }
}

fn refused(error: impl std::fmt::Display) -> FrameError {
    refuse(error.to_string())
}

fn check_live(
    context: &PrepareContext<'_>,
    target: &PassTarget,
    destination: &BoxCopyDestination,
    source: &SnapshotImage,
    validated_entry: PassEntry,
) -> Result<(), FrameError> {
    check_target(target, destination, validated_entry)?;
    check_attachment(context, destination, validated_entry)?;
    check_source(context, destination, source, validated_entry)
}

/// The live target is the validated entry's single-sample colour, without a depth.
fn check_target(
    target: &PassTarget,
    destination: &BoxCopyDestination,
    validated_entry: PassEntry,
) -> Result<(), FrameError> {
    if target.entry() != validated_entry {
        return Err(refuse(format!(
            "the live entry {} is not the validated entry {validated_entry}",
            target.entry()
        )));
    }
    let expected = destination.extent;
    if target.extent() != Some(expected) {
        return Err(refuse(format!(
            "the live destination is {:?}, not the validated {expected:?}",
            target.extent()
        )));
    }
    if target.color_formats() != [wgpu::TextureFormat::Rgba16Float] || target.samples() != 1 {
        return Err(refuse(
            "the live destination is not a single-sample Rgba16Float colour".to_owned(),
        ));
    }
    if target.depth_format().is_some() {
        return Err(refuse("the live destination attaches a depth".to_owned()));
    }
    Ok(())
}

/// The live pass attaches the backing of the validated declaration.
fn check_attachment(
    context: &PrepareContext<'_>,
    destination: &BoxCopyDestination,
    validated_entry: PassEntry,
) -> Result<(), FrameError> {
    let expected = destination.extent;
    let view = context
        .resource(destination.declaration.layer(0))
        .map_err(|_| refuse("the frame lends no view of the validated destination".to_owned()))?;
    if view.format() != wgpu::TextureFormat::Rgba16Float || view.size() != expected {
        return Err(refuse(
            "the live destination view does not match the validated declaration".to_owned(),
        ));
    }
    let pass = context.pass(validated_entry)?;
    let attached = pass
        .color
        .iter()
        .chain(&pass.additional_colors)
        .find(|color| color.resource == destination.declaration.layer(0));
    if attached.is_none_or(|color| {
        color.format != wgpu::TextureFormat::Rgba16Float
            || color.size != expected
            || color.samples != 1
    }) {
        return Err(refuse(
            "the live pass attaches a different backing than the validated destination".to_owned(),
        ));
    }
    Ok(())
}

/// The live entry samples the frame's opaque colour snapshot and nothing else.
fn check_source(
    context: &PrepareContext<'_>,
    destination: &BoxCopyDestination,
    source: &SnapshotImage,
    validated_entry: PassEntry,
) -> Result<(), FrameError> {
    let reads = context.sampled_reads(validated_entry)?;
    if reads.len() != 1 || reads[0].range().mips != (0..1) || reads[0].range().layers != (0..1) {
        return Err(refuse(
            "the live entry does not sample exactly the opaque colour at mip and layer 0"
                .to_owned(),
        ));
    }
    let expected_source = destination.source_extent;
    if reads[0].texture().width() != expected_source[0]
        || reads[0].texture().height() != expected_source[1]
    {
        return Err(refuse(
            "the live sampled read is not the frame colour snapshot".to_owned(),
        ));
    }
    if source.texture.width() != expected_source[0] || source.texture.height() != expected_source[1]
    {
        return Err(refuse(format!(
            "the live source is {}x{}, not the validated {expected_source:?}",
            source.texture.width(),
            source.texture.height()
        )));
    }
    if source.texture.sample_count() != 1 {
        return Err(refuse("the live source is multisampled".to_owned()));
    }
    Ok(())
}

/// The fragment stage reads the opaque colour snapshot at set 0, binding 0.
fn fragment_declarations() -> StageDeclarations {
    StageDeclarations {
        resources: ResourceLayout::new(vec![ResourceBinding {
            at: BindingAddress { set: 0, binding: 0 },
            source: BindingSource::Engine(EngineSemantic::named("opaque box copy source")),
            visibility: wgpu::ShaderStages::FRAGMENT,
            kind: ResourceKind::Texture {
                dimension: wgpu::TextureViewDimension::D2,
                sample: wgpu::TextureSampleType::Float { filterable: false },
                multisampled: false,
            },
        }]),
        constants: Vec::new(),
    }
}

fn build_program(
    runtime: &mut ProgramRuntime,
    declaration: &TargetDeclaration,
) -> Result<(GraphicsProgram, ExternalSet), FrameError> {
    // The vertex shader writes pixel centres, so floor(position.xy) names the
    // destination texel exactly. The HalfFrame copy starts at twice the
    // destination texel; the Frame copy replicates each block mean over its
    // 2x2 destination block.
    let pixel_coordinate = if matches!(declaration.extent, TargetExtent::HalfFrame) {
        "2 * vec2<i32>(floor(position.xy))"
    } else {
        "2 * (vec2<i32>(floor(position.xy)) / 2)"
    };
    let source = format!(
        "{FULLSCREEN_TRIANGLE_WGSL}
{}",
        include_str!("box_copy.wgsl")
    )
    .anchored(
        "compositor::game::box_copy",
        1,
        "PIXEL_COORDINATE",
        pixel_coordinate,
    );
    let stage = |entry: &str, kind, declarations| {
        StageProgram::new(
            StageModule {
                source: StageSource::Wgsl(Arc::from(source.as_str())),
                entry_point: entry.to_owned(),
                kind,
            },
            declarations,
        )
        .map_err(refused)
    };
    let fragment = fragment_declarations();
    let external = runtime
        .external_set(fragment.resources.clone())
        .map_err(refused)?;
    let program = runtime
        .graphics_program_in(
            &stage("vs", StageKind::Vertex, StageDeclarations::default())?,
            &stage("fs", StageKind::Fragment, fragment)?,
            std::slice::from_ref(&external),
        )
        .map_err(refused)?;
    Ok((program, external))
}

/// Checks the pass against its declaration and answers the destination extent.
fn validate(
    build: &GameBuild<'_>,
    spec: &GamePassSpec,
    declaration: &TargetDeclaration,
) -> Result<[u32; 2], FrameError> {
    if spec.place != GamePlace::AfterOpaqueSnapshots {
        return Err(refuse(
            "the pass must sit at AfterOpaqueSnapshots, after the snapshot writers",
        ));
    }
    if spec.snapshots
        != (SnapshotReads {
            color: true,
            ..SnapshotReads::NONE
        })
    {
        return Err(refuse("the pass must read exactly the colour snapshot"));
    }
    if !spec.reads.is_empty() {
        return Err(refuse("the pass must read no declared targets"));
    }
    if !spec.mip_reads.is_empty() {
        return Err(refuse("the pass must read no declared target mips"));
    }
    if !spec.frame_reads.is_empty() {
        return Err(refuse("the pass must read no stock frame products"));
    }
    if spec.colors.len() != 1 || spec.depth.is_some() {
        return Err(refuse("the pass writes one colour attachment and no depth"));
    }
    if !matches!(
        spec.colors.first(),
        Some(ColorOutput::Target(resource)) if *resource == declaration.layer(0)
    ) {
        return Err(refuse(
            "the pass must write the declared target's first layer",
        ));
    }
    if declaration.format != wgpu::TextureFormat::Rgba16Float
        || declaration.layers != 1
        || declaration.mips != 1
    {
        return Err(refuse(
            "the destination is a single-layer, single-mip Rgba16Float target",
        ));
    }
    output_extent(declaration.extent, build.frame.size)
        .ok_or_else(|| refuse("the destination extent is not HalfFrame or Frame"))
}

#[cfg(test)]
#[path = "box_copy_tests.rs"]
mod tests;
