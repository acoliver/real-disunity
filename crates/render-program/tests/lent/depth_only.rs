//! Passes with a depth attachment and no colour: the vertex-only programs that write them, the
//! depth bias that moves what they write and the refusals that name a state or a pass that does
//! not fit.
//!
//! `Depth32Float` is read back with the `DepthOnly` aspect and compared to closed forms of the
//! depths the vertex shaders write.

use std::sync::Arc;

use worldrunner_render_program::binding::{
    BindingAddress, BindingSource, EngineSemantic, ResourceBinding, ResourceKind, ResourceLayout,
};
use worldrunner_render_program::error::{ProgramError, UnsupportedTarget};
use worldrunner_render_program::layout::LayoutError;
use worldrunner_render_program::module::{
    StageDeclarations, StageKind, StageModule, StageProgram, StageSource,
};
use worldrunner_render_program::runtime::{
    ExternalSet, GeometryDraw, GraphicsProgram, ImportedDraw, ImportedGeometry, PipelineDraw,
    PreparedProgramDraw, ProgramRuntime, TargetSignature, VertexBufferSpec, VertexLayoutSpec,
};
use worldrunner_render_program::state::{DepthState, RasterState, RenderState};

use crate::common::{SIZE, added, signature};
use crate::support::Gpu;

/// Every entry fills columns it names of the 4x4 target with a constant depth, or with a depth
/// that rises along x.
const WGSL: &str = "
fn quad(x0: f32, x1: f32, z0: f32, z1: f32, index: u32) -> vec4<f32> {
    var xs = array<f32, 6>(x0, x1, x1, x0, x1, x0);
    var ys = array<f32, 6>(-1.0, -1.0, 1.0, -1.0, 1.0, 1.0);
    let x = xs[index];
    return vec4<f32>(x, ys[index], mix(z0, z1, (x - x0) / (x1 - x0)), 1.0);
}
@vertex fn vs_near_left(@builtin(vertex_index) index: u32) -> @builtin(position) vec4<f32> {
    return quad(-1.0, 0.0, 0.25, 0.25, index);
}
@vertex fn vs_far(@builtin(vertex_index) index: u32) -> @builtin(position) vec4<f32> {
    return quad(-1.0, 1.0, 0.75, 0.75, index);
}
@vertex fn vs_flat(@builtin(vertex_index) index: u32) -> @builtin(position) vec4<f32> {
    return quad(-1.0, 1.0, 0.375, 0.375, index);
}
@vertex fn vs_slope(@builtin(vertex_index) index: u32) -> @builtin(position) vec4<f32> {
    return quad(-1.0, 1.0, 0.25, 0.75, index);
}
struct Light { clip: vec4<f32> }
@group(0) @binding(0) var<uniform> light: Light;
@vertex fn vs_caster(@builtin(vertex_index) index: u32) -> @builtin(position) vec4<f32> {
    var us = array<f32, 6>(0.0, 1.0, 1.0, 0.0, 1.0, 0.0);
    var ys = array<f32, 6>(-1.0, -1.0, 1.0, -1.0, 1.0, 1.0);
    return vec4<f32>(mix(light.clip.x, light.clip.y, us[index]), ys[index], light.clip.z, 1.0);
}
@vertex fn vs_buffer(@location(0) position: vec3<f32>) -> @builtin(position) vec4<f32> {
    return vec4<f32>(position, 1.0);
}
@fragment fn fs() -> @location(0) vec4<f32> { return vec4<f32>(1.0); }";

const D32: wgpu::TextureFormat = wgpu::TextureFormat::Depth32Float;
/// The value a depth attachment is cleared to, and so what an undrawn texel holds.
const CLEARED: f64 = 1.0;
/// Interpolating a constant in `f32` is exact up to a few units in the last place.
const D32_TOLERANCE: f64 = 1.0e-6;
/// A constant depth that `f32` holds, written by vertices that all have it, reads back as it is.
const EXACT: f64 = 0.0;

fn stage(entry: &str, kind: StageKind) -> StageProgram {
    StageProgram::new(
        StageModule {
            source: StageSource::Wgsl(Arc::from(WGSL)),
            entry_point: entry.to_owned(),
            kind,
        },
        StageDeclarations::default(),
    )
    .unwrap()
}

fn caster(runtime: &ProgramRuntime, entry: &str) -> GraphicsProgram {
    runtime
        .vertex_only_program(&stage(entry, StageKind::Vertex))
        .unwrap()
}

/// Back faces kept, `Less` depth written with `bias`, and no colour target.
fn depth_state(bias: wgpu::DepthBiasState) -> RenderState {
    RenderState {
        raster: RasterState {
            cull: None,
            front_face: wgpu::FrontFace::Ccw,
            alpha_to_coverage: false,
        },
        depth: Some(DepthState {
            test: wgpu::CompareFunction::Less,
            write: true,
            bias,
        }),
        colors: Vec::new(),
        stencil: None,
    }
}

fn no_bias() -> wgpu::DepthBiasState {
    wgpu::DepthBiasState::default()
}

fn biased(constant: i32, slope_scale: f32) -> RenderState {
    depth_state(wgpu::DepthBiasState {
        constant,
        slope_scale,
        clamp: 0.0,
    })
}

fn depth_only(format: wgpu::TextureFormat) -> TargetSignature {
    TargetSignature::depth_only(format, 1).unwrap()
}

fn vertices(count: u32) -> ImportedGeometry {
    ImportedGeometry::Vertices { first: 0, count }
}

fn prepare(
    runtime: &mut ProgramRuntime,
    program: &GraphicsProgram,
    state: &RenderState,
    signature: TargetSignature,
) -> Result<PreparedProgramDraw, ProgramError> {
    runtime.prepare_imported_draw(
        &ImportedDraw {
            program,
            state,
            vertex_inputs: &[],
            bindings: &[],
            imports: &[],
            sets: &[],
            topology: wgpu::PrimitiveTopology::TriangleList,
            geometry: &vertices(6),
            instances: 0..1,
            owners: &[],
        },
        signature,
    )
}

/// One pass over a depth attachment cleared to 1, with nothing else attached. `retain` runs
/// before the pass opens and `record` inside it.
fn render(
    gpu: &Gpu,
    target: &wgpu::Texture,
    retain: impl FnOnce(&wgpu::CommandEncoder),
    record: impl FnOnce(&mut wgpu::RenderPass<'_>),
) {
    let view = target.create_view(&wgpu::TextureViewDescriptor::default());
    let mut frame = gpu.authority.begin(&gpu.device).unwrap();
    retain(&frame);
    {
        let mut pass = frame.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("depth only"),
            color_attachments: &[],
            depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                view: &view,
                depth_ops: Some(wgpu::Operations {
                    load: wgpu::LoadOp::Clear(1.0),
                    store: wgpu::StoreOp::Store,
                }),
                stencil_ops: None,
            }),
            ..wgpu::RenderPassDescriptor::default()
        });
        record(&mut pass);
    }
    frame.finish().submit().unwrap().index().unwrap();
}

/// The depths of one pass of `draws`, row by row.
fn drawn(gpu: &Gpu, draws: &[&PreparedProgramDraw]) -> Vec<f64> {
    let target = gpu.texture(SIZE, D32, 1);
    render(
        gpu,
        &target,
        |frame| {
            for draw in draws {
                draw.retain(frame).unwrap();
            }
        },
        |pass| {
            for draw in draws {
                worldrunner_render_program::record::ProgramPass::new(pass)
                    .record(draw, &worldrunner_render_program::record::DrawOffsets::NONE);
            }
        },
    );
    read_depth(gpu, &target)
}

/// The depth plane of a square `Depth32Float` texture, rows tightly packed.
fn read_depth(gpu: &Gpu, texture: &wgpu::Texture) -> Vec<f64> {
    assert_eq!(texture.format(), D32);
    let size = texture.width();
    let line = size * 4;
    let padded = line.next_multiple_of(wgpu::COPY_BYTES_PER_ROW_ALIGNMENT);
    let staging = gpu.device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("depth readback"),
        size: u64::from(padded * size),
        usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
        mapped_at_creation: false,
    });
    let mut frame = gpu.authority.begin(&gpu.device).unwrap();
    frame.copy_texture_to_buffer(
        wgpu::TexelCopyTextureInfo {
            texture,
            mip_level: 0,
            origin: wgpu::Origin3d::ZERO,
            aspect: wgpu::TextureAspect::DepthOnly,
        },
        wgpu::TexelCopyBufferInfo {
            buffer: &staging,
            layout: wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(padded),
                rows_per_image: Some(size),
            },
        },
        texture.size(),
    );
    let index = frame.finish().submit().unwrap().index().unwrap();
    staging
        .slice(..)
        .map_async(wgpu::MapMode::Read, |result| result.unwrap());
    gpu.device
        .poll(wgpu::PollType::Wait {
            submission_index: Some(index),
            timeout: None,
        })
        .unwrap();
    let mapped = staging.slice(..).get_mapped_range().unwrap().to_vec();
    staging.unmap();
    mapped
        .chunks_exact(padded as usize)
        .flat_map(|row| row[..line as usize].chunks_exact(4))
        .map(|bytes| f64::from(f32::from_le_bytes(bytes.try_into().unwrap())))
        .collect()
}

fn assert_depths(image: &[f64], want: impl Fn(u32, u32) -> f64, tolerance: f64, context: &str) {
    for y in 0..SIZE {
        for x in 0..SIZE {
            let (got, want) = (image[(y * SIZE + x) as usize], want(x, y));
            assert!(
                (got - want).abs() <= tolerance,
                "{context}: texel ({x}, {y}) is {got}, want {want}, bound {tolerance}"
            );
        }
    }
}

#[test]
fn a_vertex_only_program_writes_the_depth_a_closed_form_predicts() {
    let gpu = Gpu::new();
    let mut runtime = gpu.runtime();
    let state = depth_state(no_bias());
    let (near, far) = (caster(&runtime, "vs_near_left"), caster(&runtime, "vs_far"));
    assert!(near.fragment().is_none());
    assert_eq!(near.vertex().module().entry_point, "vs_near_left");
    let near = prepare(&mut runtime, &near, &state, depth_only(D32)).unwrap();
    let far = prepare(&mut runtime, &far, &state, depth_only(D32)).unwrap();

    // Alone, the near quad writes 0.25 in the two left columns and leaves the cleared depth.
    assert_depths(
        &drawn(&gpu, &[&near]),
        |x, _| if x < SIZE / 2 { 0.25 } else { CLEARED },
        D32_TOLERANCE,
        "near",
    );
    // The far quad covers everything at 0.75, and passes the `Less` test only where nothing nearer
    // was written.
    assert_depths(
        &drawn(&gpu, &[&near, &far]),
        |x, _| if x < SIZE / 2 { 0.25 } else { 0.75 },
        D32_TOLERANCE,
        "near then far",
    );
    assert_depths(
        &drawn(&gpu, &[&far, &near]),
        |x, _| if x < SIZE / 2 { 0.25 } else { 0.75 },
        D32_TOLERANCE,
        "far then near",
    );
}

/// The program of `entry`, with a fragment stage or without one: a depth bias applies to both.
fn programs(runtime: &ProgramRuntime, entry: &str) -> [GraphicsProgram; 2] {
    [
        runtime
            .graphics_program(
                &stage(entry, StageKind::Vertex),
                &stage("fs", StageKind::Fragment),
            )
            .unwrap(),
        caster(runtime, entry),
    ]
}

fn depth_with_constant_bias(flat_depth: f32, constant: i32) -> f64 {
    // A flat Depth32Float primitive has zero slope and max z = flat_depth. The WebGPU
    // depth-bias CTS uses 2^(exponent(max z) - 23), the spacing to the next float at that depth.
    // The bias here is unclamped.
    let unit = f64::from(flat_depth.next_up()) - f64::from(flat_depth);
    f64::from(flat_depth) + f64::from(constant) * unit
}

#[test]
fn depth32_constant_bias_uses_the_exponent_of_the_primitive_depth() {
    // These flat primitives have exponents -2 and -1, respectively. Float32 stores 23 fraction
    // bits, so a bias of 100 moves them by 100 * 2^-25 and 100 * 2^-24, respectively.
    for (depth, unit) in [(0.375_f32, 2.0_f64.powi(-25)), (0.75, 2.0_f64.powi(-24))] {
        for constant in [-100, 0, 100] {
            let want = f64::from(depth) + f64::from(constant) * unit;
            let got = depth_with_constant_bias(depth, constant);
            assert!(
                (got - want).abs() <= EXACT,
                "depth {depth}, constant {constant}: got {got}, want {want}"
            );
        }
    }
}

fn depth_with_slope_bias(x: u32, scale: f32) -> f64 {
    // With w = 1 and the default viewport, vs_slope spans [0, SIZE] in window x and
    // [1/4, 3/4] in depth. Each triangle has dz/dy = 0, so maxDepthSlope = |dz/dx|.
    // WebGPU samples at x + 1/2 and adds scale * maxDepthSlope (constant and clamp are zero).
    let (left_depth, right_depth) = (0.25, 0.75);
    let dz_dx = (right_depth - left_depth) / f64::from(SIZE);
    let depth = left_depth + (f64::from(x) + 0.5) * dz_dx;
    depth + f64::from(scale) * dz_dx.abs()
}

#[test]
fn depth32_slope_bias_uses_the_depth_change_per_pixel() {
    // Independent dyadic reference values for the four sample centers: z = 1/4 to 3/4
    // across four pixels, with scale 2 adding 1/4 to each interpolated depth.
    for (scale, want) in [(2.0, [9.0, 11.0, 13.0, 15.0]), (0.0, [5.0, 7.0, 9.0, 11.0])] {
        for (x, numerator) in (0..SIZE).zip(want) {
            let got = depth_with_slope_bias(x, scale);
            let want = numerator / 16.0_f64;
            assert!(
                (got - want).abs() <= EXACT,
                "column {x}, scale {scale}: got {got}, want {want}"
            );
        }
    }
}

#[test]
fn depth_bias_moves_the_written_depth_by_the_state_value() {
    let gpu = Gpu::new();
    let mut runtime = gpu.runtime();
    let flat_depth = 0.375;

    // wgpu delegates fixed-point bias to the native API, and Metal and Vulkan can differ by a
    // Depth16Unorm code. Use Depth32Float for the constant term as the WebGPU CTS does. At 3/8
    // the unit is 2^-25, and adding or subtracting 100 units leaves an exactly representable f32.
    for (index, flat) in programs(&runtime, "vs_flat").iter().enumerate() {
        for constant in [0, 100, -100] {
            let draw =
                prepare(&mut runtime, flat, &biased(constant, 0.0), depth_only(D32)).unwrap();
            let want = depth_with_constant_bias(flat_depth, constant);
            assert_depths(
                &drawn(&gpu, &[&draw]),
                |_, _| want,
                EXACT,
                &format!("program {index}, constant {constant}"),
            );
        }
    }
    // The state is part of the pipeline: three biases, three pipelines for each of two programs.
    assert_eq!(runtime.stats().pipelines_built, 6);

    // Integer window edges and half-integer sample centres are exact on the subpixel grid.
    // The slope (1/8), centre depths, and bias (0 or 1/4) are all binary fractions, so the
    // float target stores every expected depth exactly, without a UNORM conversion. Bound
    // raster arithmetic by one Depth32Float ULP at the largest result (15/16, exponent -1).
    let tolerance = f64::from(f32::EPSILON) / 2.0;
    for (index, slope) in programs(&runtime, "vs_slope").iter().enumerate() {
        for scale in [0.0, 2.0] {
            let draw = prepare(&mut runtime, slope, &biased(0, scale), depth_only(D32)).unwrap();
            assert_depths(
                &drawn(&gpu, &[&draw]),
                |x, _| depth_with_slope_bias(x, scale),
                tolerance,
                &format!("program {index}, slope scale {scale}"),
            );
        }
    }
}

#[test]
fn the_prepared_pipeline_draws_a_vertex_only_program() {
    let gpu = Gpu::new();
    let mut runtime = gpu.runtime();
    let program = runtime
        .vertex_only_program(&stage("vs_buffer", StageKind::Vertex))
        .unwrap();
    let layout = VertexLayoutSpec::new(vec![VertexBufferSpec {
        stride: 12,
        step: wgpu::VertexStepMode::Vertex,
        attributes: wgpu::vertex_attr_array![0 => Float32x3].to_vec(),
    }]);
    let state = depth_state(no_bias());
    let before = runtime.stats();
    let pipeline = runtime
        .prepare_pipeline(
            &PipelineDraw {
                program: &program,
                state: &state,
                layout: &layout,
                bindings: &[],
                imports: &[],
                sets: &[],
                owners: &[],
            },
            depth_only(D32),
        )
        .unwrap();
    // One module and one pipeline, no group, and a pipeline is not a draw.
    assert_eq!(added(before, runtime.stats()), [1, 1, 0, 0, 0]);

    // Two quads of one buffer each, the left at depth 0.4 and the right at 0.6.
    let geometry = |x0: f32, x1: f32, z: f32| {
        let corners = [
            (x0, -1.0),
            (x1, -1.0),
            (x1, 1.0),
            (x0, -1.0),
            (x1, 1.0),
            (x0, 1.0),
        ];
        let floats: Vec<f32> = corners.iter().flat_map(|&(x, y)| [x, y, z]).collect();
        let buffer = gpu.floats(wgpu::BufferUsages::VERTEX, &floats);
        GeometryDraw::new(&layout, &[buffer], &vertices(6), 0..1).unwrap()
    };
    let (left, right) = (geometry(-1.0, 0.0, 0.4), geometry(0.0, 1.0, 0.6));
    let target = gpu.texture(SIZE, D32, 1);
    render(
        &gpu,
        &target,
        |frame| pipeline.retain(frame).unwrap(),
        |pass| {
            pipeline.bind(pass);
            pipeline.draw(pass, &left).unwrap();
            pipeline.draw(pass, &right).unwrap();
        },
    );
    assert_depths(
        &read_depth(&gpu, &target),
        |x, _| if x < SIZE / 2 { 0.4 } else { 0.6 },
        D32_TOLERANCE,
        "prepared pipeline",
    );
    assert_eq!(runtime.stats().draws_prepared, 0);
}

#[test]
fn a_colour_state_on_a_depth_only_signature_is_refused() {
    let gpu = Gpu::new();
    let mut runtime = gpu.runtime();
    let with_colour = RenderState::opaque_depth();
    // A program with a fragment stage may draw into a depth-only pass, and its state still may
    // not describe a colour target.
    let fragment = stage("fs", StageKind::Fragment);
    let coloured = runtime
        .graphics_program(&stage("vs_far", StageKind::Vertex), &fragment)
        .unwrap();
    assert_eq!(
        prepare(&mut runtime, &coloured, &with_colour, depth_only(D32)).unwrap_err(),
        ProgramError::ColorStatesOnDepthOnly { states: 1 }
    );
    let program = caster(&runtime, "vs_far");
    assert_eq!(
        prepare(&mut runtime, &program, &with_colour, depth_only(D32)).unwrap_err(),
        ProgramError::ColorStatesOnDepthOnly { states: 1 }
    );
    let layout = VertexLayoutSpec::new(Vec::new());
    let error = runtime
        .prepare_pipeline(
            &PipelineDraw {
                program: &program,
                state: &with_colour,
                layout: &layout,
                bindings: &[],
                imports: &[],
                sets: &[],
                owners: &[],
            },
            depth_only(D32),
        )
        .unwrap_err();
    assert_eq!(error, ProgramError::ColorStatesOnDepthOnly { states: 1 });
    // The converse is not a depth-only pass: a colour pass needs a state for each attachment.
    assert_eq!(
        prepare(
            &mut runtime,
            &coloured,
            &depth_state(no_bias()),
            signature()
        )
        .unwrap_err(),
        ProgramError::ColorStates {
            states: 0,
            targets: 1
        }
    );
    // Nothing was built for the refusals.
    assert_eq!(runtime.stats().pipelines_built, 0);
}

#[test]
fn a_vertex_only_program_is_refused_by_name_for_a_pass_with_colour() {
    let gpu = Gpu::new();
    let mut runtime = gpu.runtime();
    let program = caster(&runtime, "vs_far");
    assert_eq!(
        prepare(
            &mut runtime,
            &program,
            &RenderState::opaque_depth(),
            signature()
        )
        .unwrap_err(),
        ProgramError::NoFragmentForColors { colors: 1 }
    );
    assert_eq!(runtime.stats().pipelines_built, 0);
}

#[test]
fn a_program_with_a_fragment_stage_draws_into_a_depth_only_pass_too() {
    let gpu = Gpu::new();
    let mut runtime = gpu.runtime();
    let program = runtime
        .graphics_program(
            &stage("vs_near_left", StageKind::Vertex),
            &stage("fs", StageKind::Fragment),
        )
        .unwrap();
    let draw = prepare(
        &mut runtime,
        &program,
        &depth_state(no_bias()),
        depth_only(D32),
    )
    .unwrap();
    assert_depths(
        &drawn(&gpu, &[&draw]),
        |x, _| if x < SIZE / 2 { 0.25 } else { CLEARED },
        D32_TOLERANCE,
        "with a fragment stage",
    );
}

#[test]
fn a_depth_only_signature_names_what_it_refuses() {
    let signature = TargetSignature::depth_only(D32, 4).unwrap();
    assert_eq!(signature.depth(), Some(D32));
    assert_eq!(signature.samples(), 4);
    assert_eq!(signature.color_count(), 0);
    assert_eq!(signature.color(), None);
    assert_eq!(signature, TargetSignature::depth_only(D32, 4).unwrap());
    assert_ne!(signature, TargetSignature::depth_only(D32, 1).unwrap());
    assert_ne!(
        signature,
        TargetSignature::depth_only(wgpu::TextureFormat::Depth16Unorm, 4).unwrap()
    );

    assert_eq!(
        TargetSignature::depth_only(wgpu::TextureFormat::Rgba8Unorm, 1).unwrap_err(),
        ProgramError::UnsupportedTarget(UnsupportedTarget::NotDepth {
            format: wgpu::TextureFormat::Rgba8Unorm
        })
    );
    for format in [
        wgpu::TextureFormat::Stencil8,
        wgpu::TextureFormat::Depth24PlusStencil8,
        wgpu::TextureFormat::Depth32FloatStencil8,
    ] {
        for samples in [1, 2, 4, 8, 16] {
            assert_eq!(
                TargetSignature::depth_only(format, samples).unwrap_err(),
                ProgramError::UnsupportedTarget(UnsupportedTarget::Stencil { format })
            );
        }
    }
    assert_eq!(
        TargetSignature::depth_only(D32, 3).unwrap_err(),
        ProgramError::UnsupportedTarget(UnsupportedTarget::SampleCount { samples: 3 })
    );
}

/// The light frame of one cascade: the columns the caster covers in clip x (from, to) and the
/// depth it writes.
fn cascade_frame(gpu: &Gpu, layout: &wgpu::BindGroupLayout, clip: [f32; 4]) -> wgpu::BindGroup {
    let buffer = gpu.floats(wgpu::BufferUsages::UNIFORM, &clip);
    gpu.device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("cascade"),
        layout,
        entries: &[wgpu::BindGroupEntry {
            binding: 0,
            resource: buffer.as_entire_binding(),
        }],
    })
}

fn lent_light(layout: &wgpu::BindGroupLayout) -> ExternalSet {
    ExternalSet {
        set: 0,
        layout: layout.clone(),
        bindings: ResourceLayout::new(vec![ResourceBinding {
            at: BindingAddress { set: 0, binding: 0 },
            source: BindingSource::Engine(EngineSemantic::named("light.frame")),
            visibility: wgpu::ShaderStages::VERTEX,
            kind: ResourceKind::Uniform { min_size: 16 },
        }]),
    }
}

/// The set-up of both caster tests: the lent layout and the program that lends it.
fn caster_with_lent_light(
    gpu: &Gpu,
    runtime: &ProgramRuntime,
) -> (wgpu::BindGroupLayout, GraphicsProgram) {
    let layout = gpu
        .device
        .create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("light"),
            entries: &[wgpu::BindGroupLayoutEntry {
                binding: 0,
                visibility: wgpu::ShaderStages::VERTEX,
                ty: wgpu::BindingType::Buffer {
                    ty: wgpu::BufferBindingType::Uniform,
                    has_dynamic_offset: false,
                    min_binding_size: None,
                },
                count: None,
            }],
        });
    let program = runtime
        .vertex_only_program_in(
            &stage("vs_caster", StageKind::Vertex),
            &[lent_light(&layout)],
        )
        .unwrap();
    (layout, program)
}

/// One prepared vertex-only draw serves every cascade: the shadow pass lends set 0 and the pass
/// owner binds the cascade's light frame, so the runtime builds a set for none of them.
#[test]
fn a_vertex_only_program_reads_a_lent_set_that_the_pass_switches_between_draws_and_passes() {
    let gpu = Gpu::new();
    let mut runtime = gpu.runtime();
    let (layout, program) = caster_with_lent_light(&gpu, &runtime);
    let vertex = stage("vs_caster", StageKind::Vertex);
    let twice = [lent_light(&layout), lent_light(&layout)];

    // Without the lent declaration the caster's light frame has no declaration at all.
    assert!(matches!(
        runtime.vertex_only_program(&vertex).err(),
        Some(ProgramError::Layout(LayoutError::UndeclaredResource {
            set: 0,
            binding: 0,
            ..
        }))
    ));
    // A set lent twice is refused by name, as for a program with a fragment stage.
    assert_eq!(
        runtime.vertex_only_program_in(&vertex, &twice).err(),
        Some(ProgramError::ExternalSetConflict { set: 0 })
    );

    assert!(program.fragment().is_none());
    assert_eq!(program.external_sets(), [0]);
    let before = runtime.stats();
    let draw = prepare(
        &mut runtime,
        &program,
        &depth_state(no_bias()),
        depth_only(D32),
    )
    .unwrap();
    // A module, a pipeline and a draw, and no bind group: the pass owner has them all.
    assert_eq!(added(before, runtime.stats()), [1, 1, 0, 0, 1]);
    assert_eq!(draw.external_sets(), [0]);

    // Cascade 0 covers the left half at depth 0.25; cascade 1 covers the right at 0.75.
    let cascades = [
        cascade_frame(&gpu, &layout, [-1.0, 0.0, 0.25, 0.0]),
        cascade_frame(&gpu, &layout, [0.0, 1.0, 0.75, 0.0]),
    ];
    assert_cascade_switching(&gpu, &draw, &cascades);
    assert_eq!(added(before, runtime.stats()), [1, 1, 0, 0, 1]);
}

fn assert_cascade_switching(
    gpu: &Gpu,
    draw: &PreparedProgramDraw,
    cascades: &[wgpu::BindGroup; 2],
) {
    let in_left_half = |x: u32| x < SIZE / 2;
    let one_pass = |groups: &[&wgpu::BindGroup]| {
        let target = gpu.texture(SIZE, D32, 1);
        render(
            gpu,
            &target,
            |frame| draw.retain(frame).unwrap(),
            |pass| {
                for group in groups {
                    pass.set_bind_group(0, *group, &[]);
                    worldrunner_render_program::record::ProgramPass::new(pass)
                        .record(draw, &worldrunner_render_program::record::DrawOffsets::NONE);
                }
            },
        );
        read_depth(gpu, &target)
    };
    // The same draw, in a pass of its own for each cascade, writes what that frame says.
    assert_depths(
        &one_pass(&[&cascades[0]]),
        |x, _| if in_left_half(x) { 0.25 } else { CLEARED },
        EXACT,
        "cascade 0 alone",
    );
    assert_depths(
        &one_pass(&[&cascades[1]]),
        |x, _| if in_left_half(x) { CLEARED } else { 0.75 },
        EXACT,
        "cascade 1 alone",
    );
    // Switching the group between draws leaves set 0 as the pass owner last bound it.
    for order in [[0, 1], [1, 0]] {
        assert_depths(
            &one_pass(&[&cascades[order[0]], &cascades[order[1]]]),
            |x, _| if in_left_half(x) { 0.25 } else { 0.75 },
            EXACT,
            &format!("cascades {order:?} in one pass"),
        );
    }
}

/// The terrain caster prepares its pipeline once and records many geometries into it; with the
/// light frame lent, the pipeline binds no set, so the pass owner's cascade group stays bound
/// whichever pipeline records after it.
#[test]
fn the_prepared_pipeline_of_a_vertex_only_program_leaves_the_lent_light_frame_bound() {
    let gpu = Gpu::new();
    let mut runtime = gpu.runtime();
    let (layout, program) = caster_with_lent_light(&gpu, &runtime);
    let state = depth_state(no_bias());
    let spec = VertexLayoutSpec::new(Vec::new());
    let pipeline = runtime
        .prepare_pipeline(
            &PipelineDraw {
                program: &program,
                state: &state,
                layout: &spec,
                bindings: &[],
                imports: &[],
                sets: &[],
                owners: &[],
            },
            depth_only(D32),
        )
        .unwrap();
    // A module and a pipeline: the runtime built no bind group for the light frame.
    assert_eq!(runtime.stats().bind_groups_built, 0);
    assert_eq!(pipeline.external_sets(), [0]);
    let geometry = GeometryDraw::new(&spec, &[], &vertices(6), 0..1).unwrap();

    let cascade = cascade_frame(&gpu, &layout, [-1.0, 1.0, 0.5, 0.0]);
    let target = gpu.texture(SIZE, D32, 1);
    render(
        &gpu,
        &target,
        |frame| pipeline.retain(frame).unwrap(),
        |pass| {
            pass.set_bind_group(0, &cascade, &[]);
            pipeline.bind(pass);
            pipeline.draw(pass, &geometry).unwrap();
        },
    );
    assert_depths(&read_depth(&gpu, &target), |_, _| 0.5, EXACT, "pipeline");
}
