//! A game material program takes its stages from separate modules and imports the resident
//! scene's own textures, which it follows through texture and scene replacement.
use super::declared_casters::{
    cast, declared_scene, game_program, masked_declared_scene, programs,
};
use super::deferred_gbuffer::{read_rgba8, route};
use super::*;
use crate::draw::{DrawError, PreparedReplacements};
use crate::object::{
    GameImportSource, GameMaterialImports, GameMaterialProgram, GameMaterialProgramError,
    GameMaterialPrograms,
};
use std::sync::Arc;
use worldrunner_render_gpu::census::ResourceClass;
use worldrunner_render_plan::SceneReplacements;
use worldrunner_render_program::binding::{
    BindingAddress, BindingSource, EngineSemantic, ResourceBinding, ResourceKind, ResourceLayout,
};
use worldrunner_render_program::module::{StageKind, StageModule, StageSource};

const SEMANTIC: &str = "game.resident_albedo";
/// The imported textures' sRGB texel. It decodes to 192.0, so every GPU rounds it alike; the shared
/// fixture's 220 decodes to 182.502.
const SRGB: [u8; 4] = [225, 225, 225, 255];
/// [`SRGB`] as the shader reads it.
const FIXTURE: [u8; 4] = [192, 192, 192, 255];
const REPLACED: [u8; 4] = [31, 197, 83, 255];

fn fragment(source: &str, entry: &str) -> StageModule {
    StageModule {
        source: StageSource::Wgsl(Arc::from(source)),
        entry_point: entry.into(),
        kind: StageKind::Fragment,
    }
}

fn registered(program: GameMaterialProgram) -> GameMaterialPrograms {
    let mut programs = GameMaterialPrograms::default();
    programs.register(program);
    programs
}

/// A program whose material 1 is bound only through its import of resident texture `texture`.
fn texture_programs(texture: u32) -> GameMaterialPrograms {
    importing_programs(
        &[(SEMANTIC, texture)],
        "@group(1) @binding(0) var albedo: texture_2d<f32>;
        @fragment fn fs_texture() -> @location(0) vec4<f32> {
            return textureLoad(albedo, vec2<i32>(0, 0), 0);
        }",
    )
}

/// As [`texture_programs`], with red from resident texture 0 and the rest from texture 1.
fn two_texture_programs() -> GameMaterialPrograms {
    importing_programs(
        &[(SEMANTIC, 0), ("game.second", 1)],
        "@group(1) @binding(0) var first: texture_2d<f32>;
        @group(1) @binding(1) var second: texture_2d<f32>;
        @fragment fn fs_texture() -> @location(0) vec4<f32> {
            let red = textureLoad(first, vec2<i32>(0, 0), 0).r;
            return vec4<f32>(red, textureLoad(second, vec2<i32>(0, 0), 0).gba);
        }",
    )
}

/// A program whose fragment stage `source` reads each named resident texture, at bindings 0, 1
/// and so on.
fn importing_programs(textures: &[(&str, u32)], source: &str) -> GameMaterialPrograms {
    let mut imports = GameMaterialImports::default();
    let mut bindings = Vec::new();
    for (binding, &(name, texture)) in (0..).zip(textures) {
        let semantic = EngineSemantic::named(name);
        imports.insert(
            semantic.clone(),
            GameImportSource::ResidentTexture(TextureHandle::from_raw(texture)),
        );
        bindings.push(ResourceBinding {
            at: BindingAddress { set: 1, binding },
            source: BindingSource::Engine(semantic),
            visibility: wgpu::ShaderStages::FRAGMENT,
            kind: ResourceKind::Texture {
                dimension: wgpu::TextureViewDimension::D2,
                sample: wgpu::TextureSampleType::Float { filterable: false },
                multisampled: false,
            },
        });
    }
    let mut program = game_program(0).with_imports(1, imports);
    program.materials.clear();
    program.material_layout = ResourceLayout::new(bindings);
    program.stages.fragment = fragment(source, "fs_texture");
    registered(program)
}

fn renderer(
    context: &GpuContext,
    scene: &RenderScene,
    programs: &GameMaterialPrograms,
) -> ShadowedScene {
    let mut renderer = shadowed(context, scene, settings()).unwrap();
    let gpu = renderer.scene_mut();
    gpu.set_game_material_programs(programs).unwrap();
    gpu.set_deferred_route(Some(route()));
    renderer
}

/// The G-buffer texels of one frame.
fn drawn(renderer: &mut ShadowedScene, context: &GpuContext) -> Vec<[u8; 4]> {
    let target = OffscreenTarget::new(context.device(), view().viewport()).unwrap();
    let mut scheduler = crate::compositor::FrameRenderer::new(context.device());
    render_target(renderer, &mut scheduler, context, &view(), &target).unwrap();
    read_rgba8(context, &renderer.scene_mut().gbuffer_texture(0).unwrap())
}

/// The declared quad covers some texels, all of `colour`, and the rest stay clear.
fn assert_only(texels: &[[u8; 4]], colour: [u8; 4]) {
    let count = texels.iter().filter(|&&texel| texel == colour).count();
    let other = texels
        .iter()
        .find(|&&texel| texel != colour && texel != [0; 4]);
    assert!(
        count > 16 && other.is_none(),
        "expected {colour:?}: it covers {count} texels, another colour is {other:?}"
    );
}

/// Replaces every named texture of `source` with one texel, in one batch.
fn replace_textures(
    renderer: &mut ShadowedScene,
    context: &GpuContext,
    source: &RenderScene,
    edits: &[(u32, [u8; 4])],
) {
    let replacements = SceneReplacements {
        textures: edits
            .iter()
            .map(|&(index, texel)| {
                (
                    TextureHandle::from_raw(index),
                    texel_texture(TextureColorSpace::Linear, texel),
                )
            })
            .collect(),
        ..SceneReplacements::default()
    };
    let prepared = PreparedReplacements::new(source, &replacements).unwrap();
    let (scene, pipelines) = renderer.scene_and_pipelines_mut();
    scene
        .replace_resources_prepared(context.device(), context.submission(), pipelines, &prepared)
        .unwrap();
}

/// The declared scene with textures of [`SRGB`].
fn import_scene() -> RenderScene {
    let texture = texel_texture(TextureColorSpace::Srgb, SRGB);
    with_textures(&declared_scene(), vec![texture.clone(), texture])
}

fn with_textures(source: &RenderScene, textures: Vec<SceneTexture>) -> RenderScene {
    RenderScene::new(SceneParts {
        resources: SceneResources::new(textures, source.resources().materials().to_vec()).unwrap(),
        geometry: source.geometry().clone(),
        terrain: None,
        effects: source.effects().cloned(),
    })
    .unwrap()
}

fn texel_texture(color_space: TextureColorSpace, texel: [u8; 4]) -> SceneTexture {
    SceneTexture::Texels {
        format: TexelFormat::Rgba8Unorm,
        color_space,
        width: 1,
        height: 1,
        mips: 1,
        bytes: texel.to_vec().into(),
    }
}

#[test]
fn a_fragment_from_another_module_draws_the_gbuffer() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = context();
    let mut program = game_program(0);
    program.stages.fragment = fragment(
        "@fragment fn fs_separate() -> @location(0) vec4<f32> {
            return vec4<f32>(0.0, 1.0, 0.0, 1.0);
        }",
        "fs_separate",
    );
    let mut renderer = renderer(&context, &declared_scene(), &registered(program));
    assert_only(&drawn(&mut renderer, &context), [0, 255, 0, 255]);
}

#[test]
fn a_masked_caster_from_another_module_cuts_the_shadow() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = context();
    let source = masked_declared_scene();
    let mut program = game_program(0);
    program.stages.masked_caster = Some(fragment(
        "@fragment fn fs_separate_caster() { discard; }",
        "fs_separate_caster",
    ));
    let missing = cast(&context, &source, None);
    let shared = cast(&context, &source, Some(programs(0)));
    let separate = cast(&context, &source, Some(registered(program)));
    assert!(shared != missing, "the shared module casts a shadow");
    assert!(
        separate == missing,
        "the separate module discards every caster texel"
    );
}

#[test]
fn a_resident_texture_import_draws_the_scene_texture_without_allocating_one() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = context();
    let mut renderer = renderer(&context, &import_scene(), &programs(0));
    let textures = || {
        context
            .submission()
            .census()
            .snapshot()
            .get(ResourceClass::Texture)
    };
    let before = textures();
    renderer
        .scene_mut()
        .set_game_material_programs(&texture_programs(0))
        .unwrap();
    assert_eq!(textures(), before, "the import allocates no texture");
    assert_only(&drawn(&mut renderer, &context), FIXTURE);
}

#[test]
fn a_resident_texture_import_follows_a_texture_replacement() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = context();
    let source = import_scene();
    let mut renderer = renderer(&context, &source, &texture_programs(0));
    assert_only(&drawn(&mut renderer, &context), FIXTURE);
    replace_textures(&mut renderer, &context, &source, &[(0, REPLACED)]);
    assert_only(&drawn(&mut renderer, &context), REPLACED);
}

#[test]
fn one_program_follows_two_textures_replaced_together() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = context();
    let source = import_scene();
    let mut renderer = renderer(&context, &source, &two_texture_programs());
    assert_only(&drawn(&mut renderer, &context), FIXTURE);
    let edits = [(0, REPLACED), (1, [9, 8, 7, 255])];
    replace_textures(&mut renderer, &context, &source, &edits);
    assert_only(&drawn(&mut renderer, &context), [31, 8, 7, 255]);
}

#[test]
fn a_resident_texture_import_follows_a_scene_replacement() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = context();
    let source = import_scene();
    let mut previous = renderer(&context, &source, &texture_programs(0));
    assert_only(&drawn(&mut previous, &context), FIXTURE);
    let mut textures = source.resources().textures().to_vec();
    textures[0] = texel_texture(TextureColorSpace::Linear, REPLACED);
    let next = with_textures(&source, textures);
    let mut next = shadowed(&context, &next, settings()).unwrap();
    next.scene_mut()
        .retain_declared_route_from(previous.scene_mut())
        .unwrap();
    assert_only(&drawn(&mut next, &context), REPLACED);
}

#[test]
fn an_unknown_resident_texture_is_refused_by_name_and_the_old_program_draws() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = context();
    let mut renderer = renderer(&context, &import_scene(), &texture_programs(0));
    let before = drawn(&mut renderer, &context);
    assert_only(&before, FIXTURE);
    let error = renderer
        .scene_mut()
        .set_game_material_programs(&texture_programs(99))
        .unwrap_err();
    let DrawError::GameProgram(refusal) = error else {
        panic!("unexpected refusal: {error}");
    };
    assert_eq!(
        refusal,
        GameMaterialProgramError::UnknownResidentTexture {
            semantic: SEMANTIC.into(),
            texture: 99,
        }
    );
    assert!(
        drawn(&mut renderer, &context) == before,
        "the old frame changed"
    );
}
