//! A camera draw whose stage samples a render texture at the screen position it derives from its
//! own clip position, as a projector or a soft-particle pass does: it places its vertices by
//! `unity_ObjectToWorld` and `unity_MatrixVP`, maps the clip position to a texture coordinate as
//! `(x + w, y * _ProjectionParams.x + w) / 2` over `w`, and like every compiled player stage
//! negates its clip Y on the way out. Drawn over the whole view, it must find in each texel of its
//! target the texel of the sampled texture at the same place, so the target equals the texture.
//! That holds only when the view's `_ProjectionParams.x` has the sign that matches the engine's
//! row order. The sampled texture is a command buffer's render with only its upper half drawn,
//! read back on a real adapter (lavapipe in CI).
//!
//! The shaders are synthetic: the data of the player's shaders is not public, so the stages
//! reproduce the properties that matter, the matrices, the screen position and the negated Y.

use glam::{Mat4, Vec3};
use worldrunner_disunity_runtime::{
    MeshChannel, MeshChannels, MeshRange, PlayerTexture, TextureSampler,
};
use worldrunner_render_program::unity::shader::ProgramShader;
use worldrunner_render_program::unity::synthetic::shaders::{POSITION_AND_UV, no_cull, variant};
use worldrunner_render_program::unity::synthetic::{
    FRAGMENT, PassSpec, VERTEX, binding, constant_buffer, matrix_member,
    shader as synthetic_shader, slot, vector_member,
};
use worldrunner_unity_serialized::shader_parameters::{ResourceKind, VariantParameters};
use worldrunner_world_simulation::World;
use worldrunner_world_simulation::graphics::{
    MaterialId, OffscreenWork, PropertyValue, RenderTextureId, ShaderSource, TargetRef, TextureRef,
};
use worldrunner_world_simulation::presentation::{Camera, Projection};

use super::super::adapter::OffscreenAdapter;
use super::super::assets::{AssetError, Assets};
use super::super::camera::projection;
use super::super::compute::ComputeAdapter;
use super::super::defaults::{ShaderFill, declared};
use super::super::flush::OffscreenHost;
use super::super::frame::Settings;
use super::super::kernels::PlayerKernels;
use super::super::shaders::{LoadedShader, ShaderLoadError, ShaderSupply};
use super::gpu::{SIDE, gpu, shader, target, vector};
use super::support::{set, snapshot, texture_slot, world};

mod ui_sampling;
mod world_reconstruction;

const ARGB32: u32 = 8;
/// The quad wound clockwise for a viewer on the negative z side, and the same quad reversed.
const FRONT: u64 = (1 << 41) + 21;
const BACK: u64 = (1 << 41) + 22;
const CLEARED: [f32; 4] = [0.0, 0.0, 1.0, 1.0];
const DRAWN: [f32; 4] = [1.0, 0.0, 0.0, 1.0];

/// Places a vertex by the draw's matrices and writes `_Tint`.
const TINT: &str = "
struct Material { tint: vec4<f32> }
struct Draw { object_to_world: mat4x4<f32>, view_projection: mat4x4<f32> }
@group(0) @binding(0) var<uniform> material: Material;
@group(0) @binding(1) var<uniform> draw: Draw;
struct VOut { @builtin(position) position: vec4<f32>, @location(0) uv: vec2<f32> }
@vertex fn vs_main(@location(0) position: vec3<f32>, @location(1) uv: vec2<f32>) -> VOut {
    var out: VOut;
    var clip = draw.view_projection * (draw.object_to_world * vec4<f32>(position, 1.0));
    clip.y = -clip.y;
    out.position = clip;
    out.uv = uv;
    return out;
}
@fragment fn fs_main(in: VOut) -> @location(0) vec4<f32> { return material.tint; }";

/// Places a vertex by the draw's matrices and samples `_Source` at its screen position.
const SCREEN: &str = "
struct Material { tint: vec4<f32> }
struct Draw {
    object_to_world: mat4x4<f32>,
    view_projection: mat4x4<f32>,
    projection_params: vec4<f32>,
}
@group(0) @binding(0) var<uniform> material: Material;
@group(0) @binding(1) var<uniform> draw: Draw;
@group(0) @binding(2) var source: texture_2d<f32>;
@group(0) @binding(3) var source_sampler: sampler;
struct VOut { @builtin(position) position: vec4<f32>, @location(0) screen: vec4<f32> }
@vertex fn vs_main(@location(0) position: vec3<f32>, @location(1) uv: vec2<f32>) -> VOut {
    var out: VOut;
    let clip = draw.view_projection * (draw.object_to_world * vec4<f32>(position, 1.0));
    out.screen = vec4<f32>(
        (clip.x + clip.w) * 0.5,
        (clip.y * draw.projection_params.x + clip.w) * 0.5,
        uv.x * 0.0,
        clip.w,
    );
    out.position = vec4<f32>(clip.x, -clip.y, clip.z, clip.w);
    return out;
}
@fragment fn fs_main(in: VOut) -> @location(0) vec4<f32> {
    return textureSample(source, source_sampler, in.screen.xy / in.screen.w) * material.tint;
}";

fn draw_buffer(screen: bool) -> worldrunner_unity_serialized::shader_parameters::ConstantBuffer {
    let mut members = vec![
        matrix_member("unity_ObjectToWorld", 0),
        matrix_member("unity_MatrixVP", 64),
    ];
    if screen {
        members.push(vector_member("_ProjectionParams", 128));
    }
    constant_buffer("Draw", if screen { 144 } else { 128 }, members)
}

fn parameters(screen: bool) -> VariantParameters {
    let mut bindings = vec![
        binding(
            "Material",
            slot(0, 0, FRAGMENT),
            ResourceKind::ConstantBuffer,
        ),
        binding("Draw", slot(0, 1, VERTEX), ResourceKind::ConstantBuffer),
    ];
    if screen {
        bindings.push(binding(
            "_Source",
            slot(0, 2, FRAGMENT),
            ResourceKind::Texture {
                sampler: Some(slot(0, 3, FRAGMENT)),
                dimension: 4,
            },
        ));
        bindings.push(binding(
            "",
            slot(0, 3, FRAGMENT),
            ResourceKind::Sampler { state: 0 },
        ));
    }
    VariantParameters {
        constant_buffers: vec![
            constant_buffer("Material", 16, vec![vector_member("_Tint", 0)]),
            draw_buffer(screen),
        ],
        bindings,
    }
}

/// `stage` tints; `screen` samples `_Source` at its screen position.
struct Shaders;

impl ShaderSupply for Shaders {
    fn load(&mut self, source: &ShaderSource) -> Result<LoadedShader, ShaderLoadError> {
        if source.file == "reconstruction" {
            return Ok(world_reconstruction::reconstruction_shader());
        }
        let screen = source.file == "screen";
        let mut spec = variant(
            &[],
            if screen { SCREEN } else { TINT },
            "fs_main",
            parameters(screen),
        );
        spec.channels = POSITION_AND_UV.to_vec();
        let pass = PassSpec {
            tags: Vec::new(),
            variants: vec![spec],
        };
        let synthetic = no_cull(synthetic_shader(&[], &[pass]));
        let texture_defaults = declared(&synthetic.shader);
        let program = ProgramShader::new(synthetic.shader, synthetic.chunks).unwrap();
        Ok(LoadedShader {
            passes: program.pass_count(),
            program,
            queue: 2000,
            texture_defaults,
            declared_defaults: Vec::new(),
            fill: ShaderFill::default(),
        })
    }
}

/// The player's quad: four vertices in the plane z = 0 over -0.5 to 0.5.
struct Quads;

impl Assets for Quads {
    fn mesh(&self, identity: u64, known: u64) -> Result<Option<MeshChannels>, AssetError> {
        if known == 1 || (identity != FRONT && identity != BACK) {
            return Ok(None);
        }
        let indices = if identity == FRONT {
            vec![0, 3, 1, 3, 0, 2]
        } else {
            vec![0, 1, 3, 3, 2, 0]
        };
        let positions = [
            -0.5, -0.5, 0.0, 0.5, -0.5, 0.0, -0.5, 0.5, 0.0, 0.5, 0.5, 0.0,
        ];
        let coordinates = [0.0, 0.0, 1.0, 0.0, 0.0, 1.0, 1.0, 1.0];
        Ok(Some(MeshChannels {
            generation: 1,
            vertex_count: 4,
            channels: vec![
                MeshChannel {
                    number: 0,
                    dimension: 3,
                    data: positions.to_vec(),
                },
                MeshChannel {
                    number: 4,
                    dimension: 2,
                    data: coordinates.to_vec(),
                },
            ],
            indices,
            ranges: vec![MeshRange {
                start: 0,
                count: 6,
                base_vertex: 0,
                topology: 0,
            }],
        }))
    }

    fn texture(&self, _: u64, _: u64) -> Result<Option<PlayerTexture>, AssetError> {
        Ok(None)
    }

    fn sampler(&self, _: u64) -> Result<Option<TextureSampler>, AssetError> {
        Ok(None)
    }
}

fn host(directory: &std::path::Path) -> OffscreenHost {
    host_on(directory, gpu())
}

fn host_on(directory: &std::path::Path, gpu: super::gpu::Gpu) -> OffscreenHost {
    OffscreenHost::new(
        gpu.runtime,
        gpu.arena,
        OffscreenAdapter::with_supply(Shaders, Settings::cameras()),
        ComputeAdapter::new(PlayerKernels::new(directory)),
    )
}

/// The view the engine layer gives a camera at -2 on z looking along +z.
fn view() -> Mat4 {
    Mat4::from_scale(Vec3::new(1.0, 1.0, -1.0))
        * Mat4::from_translation(Vec3::new(0.0, 0.0, -2.0)).inverse()
}

/// The projection of a square view a quarter turn wide, as a camera records it. At the distance
/// of 2 the view spans -2 to 2 on each axis.
fn lens() -> Mat4 {
    let settings = Camera {
        projection: Projection::Perspective,
        field_of_view: 90.0,
        near: 0.3,
        far: 100.0,
        ..Camera::default()
    };
    projection(&settings, 1.0)
}

/// Binds `into`, clears it to [`CLEARED`], sets the view and draws both windings of the quad
/// placed by `matrix` with `material`.
fn draw_into(world: &mut World, into: RenderTextureId, material: MaterialId, matrix: Mat4) {
    let draw = |mesh| OffscreenWork::DrawMesh {
        mesh,
        matrix: matrix.to_cols_array(),
        material,
        submesh: 0,
        pass: 0,
        block: None,
        instances: 1,
    };
    let commands = [
        OffscreenWork::SetRenderTarget {
            color: vec![TargetRef::Render(into)],
            depth: None,
            mip: 0,
            face: -1,
            slice: -1,
        },
        OffscreenWork::ClearRenderTarget {
            color: true,
            depth: false,
            stencil: false,
            value: CLEARED,
            depth_value: 1.0,
            stencil_value: 0,
        },
        OffscreenWork::SetViewProjection {
            view: view().to_cols_array(),
            projection: lens().to_cols_array(),
        },
        draw(FRONT),
        draw(BACK),
    ];
    for command in commands {
        world.record_offscreen(command).unwrap();
    }
}

/// Every texel of `textures` after one flush, rows bottom first.
fn read(mut world: World, textures: [RenderTextureId; 2]) -> [Vec<[f32; 4]>; 2] {
    let directory = tempfile::tempdir().unwrap();
    let mut host = host(directory.path());
    let requests = textures.map(|texture| {
        world
            .request_texture_pixels(texture, 0, 0, SIDE, SIDE)
            .unwrap()
    });
    let snapshot = snapshot(&mut world);
    let outcome = host.flush(&snapshot, &Quads).unwrap();
    outcome.apply(&mut world).unwrap();
    assert!(
        outcome.report.failures.is_empty(),
        "{:?}",
        outcome.report.failures
    );
    requests.map(|request| {
        world
            .take_texture_pixels(request)
            .unwrap()
            .chunks_exact(4)
            .map(|texel| [texel[0], texel[1], texel[2], texel[3]])
            .collect()
    })
}

#[test]
fn a_camera_draw_that_samples_at_its_screen_position_finds_the_texel_under_it() {
    let mut world = world();
    let (source, drawn) = (target(&mut world, ARGB32), target(&mut world, ARGB32));
    let stage = shader(&mut world, "stage");
    let tint = world.create_material(stage).unwrap();
    vector(&mut world, tint, "_Tint", DRAWN);
    let upper_half = Mat4::from_translation(Vec3::new(0.0, 1.0, 0.0))
        * Mat4::from_scale(Vec3::new(4.0, 2.0, 1.0));
    draw_into(&mut world, source, tint, upper_half);
    let screen = shader(&mut world, "screen");
    let sampling = world.create_material(screen).unwrap();
    vector(&mut world, sampling, "_Tint", [1.0; 4]);
    set(
        &mut world,
        sampling,
        PropertyValue::Texture("_Source".into(), texture_slot(TextureRef::Render(source))),
    );
    draw_into(
        &mut world,
        drawn,
        sampling,
        Mat4::from_scale(Vec3::new(4.0, 4.0, 1.0)),
    );

    let [sampled, copied] = read(world, [source, drawn]);

    // Rows bottom first: the upper half of the view is rows 2 and 3 of the four.
    let side = SIDE as usize;
    let upper_half: Vec<[f32; 4]> = (0..side * side)
        .map(|index| {
            if index / side >= side / 2 {
                DRAWN
            } else {
                CLEARED
            }
        })
        .collect();
    assert_eq!(sampled, upper_half, "the sampled texture");
    assert_eq!(copied, sampled, "every texel, rows bottom first");
}
