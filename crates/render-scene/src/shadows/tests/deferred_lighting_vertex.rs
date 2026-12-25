//! A deferred route may bring its own lighting vertex stage, which the engine draws as its
//! full-screen triangle and which reads the same lighting inputs as the fragment stage.
use super::declared_casters::{declared_scene, programs};
use super::deferred_gbuffer::{ALBEDO, read_rgba8, route};
use super::deferred_plain::render_plain;
use super::fixture::{settings, view};
use super::*;
use std::sync::Arc;
use worldrunner_render_program::binding::{
    BindingAddress, BindingSource, EngineSemantic, ResourceBinding, ResourceKind, ResourceLayout,
};
use worldrunner_render_program::module::StageSource;

/// The game's triangle, by vertex index, as the engine draws it. The interpolant carries the
/// cascade count the uniform holds, so the fragment shows both stages read the inputs.
const VERTEX: &str = "
struct Matrices { m: array<mat4x4<f32>, 4>, v: array<vec4<f32>, 3>, params: vec4<f32>, shape: vec4<f32> }
@group(1) @binding(2) var<uniform> shadow: Matrices;
struct Out { @builtin(position) position: vec4<f32>, @location(0) view: vec3<f32> }
@vertex fn vs_light(@builtin(vertex_index) i: u32) -> Out {
    let corner = array<vec2<f32>, 3>(vec2<f32>(-1.0, -1.0), vec2<f32>(3.0, -1.0), vec2<f32>(-1.0, 3.0))[i];
    return Out(vec4<f32>(corner, 1.0, 1.0), vec3<f32>(0.5, 0.25 + shadow.params.x * 0.25, 0.75));
}";

const FRAGMENT: &str = "
struct Matrices { m: array<mat4x4<f32>, 4>, v: array<vec4<f32>, 3>, params: vec4<f32>, shape: vec4<f32> }
@group(1) @binding(2) var<uniform> shadow: Matrices;
@fragment fn fs_light(@location(0) view: vec3<f32>) -> @location(0) vec4<f32> {
    return vec4<f32>(view.x, view.y, view.z + shadow.params.y * 0.0, 1.0);
}";

fn matrices(visibility: wgpu::ShaderStages) -> ResourceLayout {
    use crate::draw::deferred::lighting_inputs::SHADOW_MATRICES;
    ResourceLayout::new(vec![ResourceBinding {
        at: BindingAddress { set: 1, binding: 2 },
        source: BindingSource::Engine(EngineSemantic::named(SHADOW_MATRICES)),
        visibility,
        kind: ResourceKind::Uniform { min_size: 336 },
    }])
}

fn vertex_route() -> crate::draw::DeferredRoute {
    route()
        .with_lighting(
            StageSource::Wgsl(Arc::from(FRAGMENT)),
            "fs_light",
            matrices(wgpu::ShaderStages::FRAGMENT),
        )
        .with_lighting_vertex(
            StageSource::Wgsl(Arc::from(VERTEX)),
            "vs_light",
            matrices(wgpu::ShaderStages::VERTEX),
        )
}

fn covered(image: &[[u8; 4]], albedo: &[[u8; 4]]) -> Vec<[u8; 4]> {
    assert!(albedo.contains(&ALBEDO), "the declared quad draws");
    albedo
        .iter()
        .zip(image)
        .filter(|(texel, _)| **texel == ALBEDO)
        .map(|(_, pixel)| *pixel)
        .collect()
}

/// Every covered texel shows the one interpolant the vertex stage wrote, ordered g < r < b.
fn assert_interpolant(lit: &[[u8; 4]]) -> [u8; 4] {
    let first = lit[0];
    assert!(lit.iter().all(|pixel| *pixel == first), "{first:?}");
    assert!(first[1] < first[0] && first[0] < first[2], "{first:?}");
    first
}

#[test]
fn the_plain_lighting_pass_draws_the_routes_vertex_stage() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = context();
    let (image, albedo) = render_plain(&context, Some(vertex_route()));
    assert_interpolant(&covered(&image, &albedo.unwrap()));
}

#[test]
fn the_shadowed_lighting_vertex_stage_reads_the_frames_inputs() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = context();
    let (plain, albedo) = render_plain(&context, Some(vertex_route()));
    let neutral = assert_interpolant(&covered(&plain, &albedo.unwrap()));
    let mut renderer = shadowed(&context, &declared_scene(), settings()).unwrap();
    let gpu = renderer.scene_mut();
    gpu.set_game_material_programs(&programs(0)).unwrap();
    gpu.set_deferred_route(Some(vertex_route()));
    let mut target =
        crate::offscreen::OffscreenTarget::new(context.device(), view().viewport()).unwrap();
    let mut scheduler = crate::compositor::FrameRenderer::new(context.device());
    render_target(&mut renderer, &mut scheduler, &context, &view(), &target).unwrap();
    let image: Vec<[u8; 4]> = target
        .read_rgba8(&context)
        .unwrap()
        .pixels
        .chunks_exact(4)
        .map(|texel| [texel[0], texel[1], texel[2], texel[3]])
        .collect();
    let albedo = read_rgba8(&context, &renderer.scene_mut().gbuffer_texture(0).unwrap());
    let lit = covered(&image, &albedo);
    let first = lit[0];
    assert!(lit.iter().all(|pixel| *pixel == first), "{first:?}");
    assert!(
        first[1] > neutral[1],
        "the shadowed frame's cascades raise green over the neutral {neutral:?}: {first:?}"
    );
}

/// Reads a colour from a uniform the game lends under its own semantic.
const GAME_FRAGMENT: &str = "
@group(1) @binding(3) var<uniform> tint: vec4<f32>;
@fragment fn fs_light() -> @location(0) vec4<f32> { return tint; }";

#[test]
fn the_lighting_pass_reads_resources_the_game_lends_by_name() {
    use worldrunner_render_program::runtime::{Import, ImportTable};
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = context();
    let tint = context.device().create_buffer(&wgpu::BufferDescriptor {
        label: Some("game lighting tint"),
        size: 16,
        usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    });
    let colour: Vec<u8> = [0.0_f32, 1.0, 0.0, 1.0]
        .into_iter()
        .flat_map(f32::to_le_bytes)
        .collect();
    context.submission().write_buffer(&tint, 0, &colour);
    let semantic = EngineSemantic::named("hlsl.MainParams");
    let route = route()
        .with_lighting(
            StageSource::Wgsl(Arc::from(GAME_FRAGMENT)),
            "fs_light",
            ResourceLayout::new(vec![ResourceBinding {
                at: BindingAddress { set: 1, binding: 3 },
                source: BindingSource::Engine(semantic.clone()),
                visibility: wgpu::ShaderStages::FRAGMENT,
                kind: ResourceKind::Uniform { min_size: 16 },
            }]),
        )
        .with_lighting_imports(ImportTable::new().with(Import::buffer(semantic, tint)));
    let (image, albedo) = render_plain(&context, Some(route));
    let lit = covered(&image, &albedo.unwrap());
    assert!(
        lit.iter()
            .all(|pixel| pixel[0] <= 2 && pixel[1] >= 125 && pixel[2] <= 2),
        "the game's green: {:?}",
        lit.first()
    );
}
