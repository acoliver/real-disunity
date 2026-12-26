//! The mip level a player's fragment stage reads: a combined image sampler read with a level
//! bias, an explicit level or explicit gradients, stored as SPIR-V and drawn through the same
//! preparation as a player's variant.

use std::collections::BTreeMap;

use rspirv::binary::Assemble;
use rspirv::dr::{Builder, Operand};
use rspirv::spirv::{
    AddressingModel, Capability, Decoration, Dim, ExecutionMode, ExecutionModel, FunctionControl,
    ImageFormat, ImageOperands, MemoryModel, StorageClass,
};
use worldrunner_render_program::ids::{MaterialId, ShaderId, TextureId};
use worldrunner_render_program::layers::{PropertyLayer, TextureInput};
use worldrunner_render_program::sampler::{Filter, SamplerState, Wrap};
use worldrunner_render_program::unity::offscreen::frame::{
    Material, OffscreenFrame, Record, SourceDimension, SourceTexture,
};
use worldrunner_render_program::unity::shader::ProgramShader;
use worldrunner_render_program::unity::synthetic::shaders::{no_cull, variant};
use worldrunner_render_program::unity::synthetic::{FRAGMENT, PassSpec, binding, shader, slot};
use worldrunner_unity_serialized::shader_parameters::{ResourceKind, VariantParameters};

use super::rig::{BLIT_QUAD, RGBA8, Rig, blit_quad, pixel, source, texture};

const SHADER: ShaderId = ShaderId(2);
const SOURCE: TextureId = TextureId(5);
const ALBEDO: TextureId = TextureId(7);
const TARGET: TextureId = TextureId(11);

/// The sampled texture is 64 texels across with a full chain and the target 4 pixels, so
/// neighbouring pixels are 16 texels apart and an unbiased read takes level 4.
const SIZE: u32 = 64;
const LEVELS: u32 = 7;
const LAYERS: u32 = 2;

const VERTEX_WGSL: &str = "
struct VOut { @builtin(position) position: vec4<f32>, @location(0) uv: vec2<f32> }
@vertex fn vs_main(@location(0) position: vec3<f32>, @location(1) uv: vec2<f32>) -> VOut {
    var out: VOut;
    out.position = vec4<f32>(position, 1.0);
    out.uv = uv;
    return out;
}";

/// How the fragment stage chooses the level.
#[derive(Clone, Copy, Debug)]
enum Read {
    Implicit,
    Bias(f32),
    Level(f32),
    /// Gradients of this much of the texture for each pixel, along u in x and along v in y.
    Gradient(f32),
    /// The gradients of the coordinate, from `OpDPdx` and `OpDPdy`.
    OwnGradient,
}

const READS: [(Read, u8); 9] = [
    (Read::Implicit, 4),
    (Read::Bias(-2.0), 2),
    (Read::Bias(1.0), 5),
    (Read::Level(0.0), 0),
    (Read::Level(3.0), 3),
    (Read::Gradient(1.0 / 64.0), 0),
    (Read::Gradient(1.0 / 8.0), 3),
    (Read::Gradient(1.0), 6),
    (Read::OwnGradient, 4),
];

fn texel(layer: u32, level: u8) -> [u8; 4] {
    [10 + 30 * level, if layer == 0 { 0 } else { 200 }, 0, 255]
}

/// The types and variables of the fragment stage.
struct Stage {
    void: u32,
    float: u32,
    vec2: u32,
    vec3: u32,
    vec4: u32,
    sampled: u32,
    uv: u32,
    albedo: u32,
    color: u32,
}

fn declare(b: &mut Builder, arrayed: bool) -> Stage {
    let void = b.type_void();
    let float = b.type_float(32, None);
    let [vec2, vec3, vec4] = [2, 3, 4].map(|count| b.type_vector(float, count));
    let image = b.type_image(
        float,
        Dim::Dim2D,
        0,
        u32::from(arrayed),
        0,
        1,
        ImageFormat::Unknown,
        None,
    );
    let sampled = b.type_sampled_image(image);
    let mut global = |ty, class, decorations: &[(Decoration, u32)]| {
        let pointer = b.type_pointer(None, class, ty);
        let variable = b.variable(pointer, None, class, None);
        for &(decoration, value) in decorations {
            b.decorate(variable, decoration, [Operand::LiteralBit32(value)]);
        }
        variable
    };
    let uv = global(vec2, StorageClass::Input, &[(Decoration::Location, 0)]);
    let place = [(Decoration::DescriptorSet, 0), (Decoration::Binding, 0)];
    let albedo = global(sampled, StorageClass::UniformConstant, &place);
    let color = global(vec4, StorageClass::Output, &[(Decoration::Location, 0)]);
    Stage {
        void,
        float,
        vec2,
        vec3,
        vec4,
        sampled,
        uv,
        albedo,
        color,
    }
}

/// The image operands of `read` and their values.
fn operands(b: &mut Builder, stage: &Stage, uv: u32, read: Read) -> (ImageOperands, Vec<u32>) {
    let mut constant = |value: f32| b.constant_bit32(stage.float, value.to_bits());
    match read {
        Read::Implicit => (ImageOperands::NONE, Vec::new()),
        Read::Bias(bias) => (ImageOperands::BIAS, vec![constant(bias)]),
        Read::Level(level) => (ImageOperands::LOD, vec![constant(level)]),
        Read::Gradient(step) => {
            let (zero, step) = (constant(0.0), constant(step));
            let along = [[step, zero], [zero, step]];
            let along = along.map(|parts| b.constant_composite(stage.vec2, parts));
            (ImageOperands::GRAD, along.to_vec())
        }
        Read::OwnGradient => {
            let x = b.d_pdx(stage.vec2, None, uv).unwrap();
            let y = b.d_pdy(stage.vec2, None, uv).unwrap();
            (ImageOperands::GRAD, vec![x, y])
        }
    }
}

/// A fragment stage that returns one read of the combined sampler at set 0, binding 0, from
/// layer 1 when the image is an array.
fn fragment(read: Read, arrayed: bool) -> Vec<u32> {
    let mut b = Builder::new();
    b.set_version(1, 0);
    b.capability(Capability::Shader);
    b.memory_model(AddressingModel::Logical, MemoryModel::GLSL450);
    let stage = declare(&mut b, arrayed);
    let layer = b.constant_bit32(stage.float, 1.0f32.to_bits());
    let ty = b.type_function(stage.void, []);
    let main = b
        .begin_function(stage.void, None, FunctionControl::NONE, ty)
        .unwrap();
    b.begin_block(None).unwrap();
    let uv = b.load(stage.vec2, None, stage.uv, None, []).unwrap();
    let (kind, values) = operands(&mut b, &stage, uv, read);
    let at = if arrayed {
        b.composite_construct(stage.vec3, None, [uv, layer])
            .unwrap()
    } else {
        uv
    };
    let image = b.load(stage.sampled, None, stage.albedo, None, []).unwrap();
    let values = values.into_iter().map(Operand::IdRef);
    let color = if kind.intersects(ImageOperands::LOD | ImageOperands::GRAD) {
        b.image_sample_explicit_lod(stage.vec4, None, image, at, kind, values)
    } else {
        let kind = (!kind.is_empty()).then_some(kind);
        b.image_sample_implicit_lod(stage.vec4, None, image, at, kind, values)
    }
    .unwrap();
    b.store(stage.color, color, None, []).unwrap();
    b.ret().unwrap();
    b.end_function().unwrap();
    b.entry_point(
        ExecutionModel::Fragment,
        main,
        "main",
        [stage.uv, stage.color],
    );
    b.execution_mode(main, ExecutionMode::OriginUpperLeft, []);
    b.module().assemble()
}

fn program(read: Read, arrayed: bool) -> ProgramShader {
    let parameters = VariantParameters {
        constant_buffers: Vec::new(),
        bindings: vec![binding(
            "_Albedo",
            slot(0, 0, FRAGMENT),
            ResourceKind::Texture {
                sampler: None,
                dimension: if arrayed { 10 } else { 4 },
            },
        )],
    };
    let mut spec = variant(&[], VERTEX_WGSL, "main", parameters);
    spec.fragment_spirv = Some(fragment(read, arrayed));
    let synthetic = no_cull(shader(
        &[],
        &[PassSpec {
            tags: Vec::new(),
            variants: vec![spec],
        }],
    ));
    ProgramShader::new(synthetic.shader, synthetic.chunks).unwrap()
}

/// A texture whose every level of every layer is one colour of its own, read with a bilinear
/// sampler, which takes the nearest level.
fn chain(arrayed: bool) -> SourceTexture {
    let layers = if arrayed { LAYERS } else { 1 };
    let bytes = (0..layers)
        .flat_map(|layer| (0_u8..).zip(0..LEVELS).map(move |level| (layer, level)))
        .flat_map(|(layer, (level, shift))| {
            texel(layer, level).repeat(((SIZE >> shift) * (SIZE >> shift)) as usize)
        })
        .collect();
    SourceTexture {
        id: ALBEDO,
        dimension: if arrayed {
            SourceDimension::D2Array(LAYERS)
        } else {
            SourceDimension::D2
        },
        size: [SIZE, SIZE],
        graphics_format: RGBA8,
        bytes,
        mips: LEVELS,
        sampler: Some(SamplerState::new(
            Wrap::Repeat,
            Wrap::Repeat,
            Filter::Bilinear,
        )),
    }
}

fn frame() -> OffscreenFrame {
    let mut properties = PropertyLayer::default();
    properties.textures.insert(
        "_Albedo".to_owned(),
        TextureInput {
            texture: ALBEDO,
            sampler: None,
        },
    );
    let material = Material {
        revision: 0,
        shader: Some(SHADER),
        keywords: Vec::new(),
        properties,
        fallback: PropertyLayer::default(),
        below_globals: PropertyLayer::default(),
        render_queue: 2000,
    };
    OffscreenFrame {
        blit_mesh: Some(BLIT_QUAD),
        render_textures: vec![texture(11, [4, 4])],
        materials: BTreeMap::from([(MaterialId(1), material)]),
        records: vec![Record::Blit {
            source: SOURCE,
            target: TARGET,
            material: Some(MaterialId(1)),
            pass: 0,
        }],
        ..OffscreenFrame::default()
    }
}

/// The colour each pixel of the target has after one read, when all of them agree.
fn drawn(read: Read, arrayed: bool) -> [u8; 4] {
    let mut rig = Rig::new();
    rig.state.add_shader(SHADER, program(read, arrayed));
    rig.state
        .set_mesh(&mut rig.runtime, BLIT_QUAD, &blit_quad())
        .unwrap();
    for held in [source(5, [1, 1], vec![255; 4]), chain(arrayed)] {
        rig.state.set_texture(&mut rig.runtime, &held).unwrap();
    }
    let image = rig.run(&frame(), &[(TARGET, 0, 0)]).unwrap().remove(0);
    let first = pixel(&image, 4, (0, 0));
    assert_eq!(image, first.repeat(16), "{read:?}, array: {arrayed}");
    first
}

fn assert_levels(arrayed: bool) {
    let read = READS.map(|(read, _)| (format!("{read:?}"), drawn(read, arrayed)));
    let layer = u32::from(arrayed);
    let expected = READS.map(|(read, level)| (format!("{read:?}"), texel(layer, level)));
    assert_eq!(read, expected);
}

#[test]
fn a_combined_sampler_reads_the_level_its_bias_level_or_gradients_ask_for() {
    assert_levels(false);
}

#[test]
fn a_combined_array_sampler_reads_the_level_its_bias_level_or_gradients_ask_for() {
    assert_levels(true);
}
