use super::*;
use crate::object::prepared::GameProgramError;

pub(super) fn assert_group_refusal_preserves_scene(
    candidate: &GameMaterialPrograms,
    scene: &RenderScene,
    installed: &GameMaterialPrograms,
    expected: impl FnOnce(GameProgramError) -> bool,
) {
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = context();
    let mut renderer = shadowed(&context, scene, settings()).unwrap();
    renderer
        .scene_mut()
        .set_game_material_programs(installed)
        .unwrap();
    renderer.scene_mut().set_deferred_route(Some(route()));
    frame(&mut renderer, &context);
    let texture = renderer.scene_mut().gbuffer_texture(0).unwrap();
    let before = read_rgba8(&context, &texture);
    assert!(
        before.iter().any(|pixel| *pixel != [0; 4]),
        "installed programs draw before refusal"
    );
    let census = context.submission().census().snapshot().total();
    let error = renderer
        .scene_mut()
        .set_game_material_programs(candidate)
        .expect_err("invalid group installation must be refused");
    let description = format!("{error:?}");
    let matches = match error {
        DrawError::GameProgram(error) => expected(error),
        _ => false,
    };
    assert!(
        matches,
        "refusal returned the wrong error variant or fields: {description}"
    );
    assert_eq!(context.submission().census().snapshot().total(), census);
    frame(&mut renderer, &context);
    let texture = renderer.scene_mut().gbuffer_texture(0).unwrap();
    assert_eq!(
        read_rgba8(&context, &texture),
        before,
        "refusal keeps installed pixels"
    );
    assert_eq!(
        context.submission().census().snapshot().total(),
        census,
        "refused replacement leaves the census unchanged after another frame"
    );
}

fn renderer_with_programs(context: &GpuContext, programs: &GameMaterialPrograms) -> ShadowedScene {
    let mut renderer = shadowed(context, &declared_scene(), settings()).unwrap();
    renderer
        .scene_mut()
        .set_game_material_programs(programs)
        .unwrap();
    renderer.scene_mut().set_deferred_route(Some(route()));
    renderer
}

fn invalid_vertex_programs() -> GameMaterialPrograms {
    let mut program = resident_texture_program(0);
    program.stages.vertex = StageModule {
        source: StageSource::Wgsl(Arc::from(
            "@vertex fn vs_game(@location(7) orphaned: vec2<f32>) -> @builtin(position) vec4<f32> { return vec4<f32>(orphaned, 0.0, 1.0); }",
        )),
        entry_point: "vs_game".into(),
        kind: StageKind::Vertex,
    };
    let mut programs = GameMaterialPrograms::default();
    programs.register(program);
    programs
}

#[test]
fn refused_declared_import_keeps_rendering_the_installed_program() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = context();
    let programs = register_texture_program(0);
    let mut renderer = renderer_with_programs(&context, &programs);
    frame(&mut renderer, &context);
    let albedo = renderer.scene_mut().gbuffer_texture(0).unwrap();
    let before = read_rgba8(&context, &albedo);
    let colour = [182, 182, 182, 255];
    assert_drawn_colour(&before, colour);
    assert_ne!(
        before[0], colour,
        "the clear texel is not the program colour"
    );

    let error = renderer
        .scene_mut()
        .set_game_material_programs(&register_texture_program(99))
        .unwrap_err();
    assert!(matches!(
        error,
        DrawError::GameProgram(
            crate::object::prepared::GameProgramError::UnknownResidentTexture { texture: 99, .. }
        )
    ));
    frame(&mut renderer, &context);
    let albedo = renderer.scene_mut().gbuffer_texture(0).unwrap();
    let after = read_rgba8(&context, &albedo);
    assert!(
        after == before,
        "a refused install leaves the old frame intact"
    );
}

#[test]
fn refused_vertex_input_keeps_installed_program_and_census() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = context();
    let programs = register_texture_program(0);
    let mut renderer = renderer_with_programs(&context, &programs);
    frame(&mut renderer, &context);
    let colour = [182, 182, 182, 255];
    let before = read_rgba8(&context, &renderer.scene_mut().gbuffer_texture(0).unwrap());
    assert_drawn_colour(&before, colour);
    let installed = renderer.scene_mut().installed_programs_for_test();
    assert_eq!(installed.keys().copied().collect::<Vec<_>>(), vec![0]);
    let census = context.submission().census().snapshot().total();
    let error = renderer
        .scene_mut()
        .set_game_material_programs(&invalid_vertex_programs())
        .unwrap_err();
    match error {
        DrawError::GameProgram(crate::object::prepared::GameProgramError::VertexInput {
            format,
            slot,
            entry_point,
            field,
            reason,
        }) => {
            assert_eq!(format, 0);
            assert_eq!(slot, None);
            assert_eq!(entry_point, "vs_game");
            assert_eq!(field, "orphaned");
            assert!(reason.contains("location 7"), "{reason}");
        }
        other => panic!("unexpected refusal: {other:?}"),
    }
    let after_refusal = renderer.scene_mut().installed_programs_for_test();
    assert_eq!(
        after_refusal, installed,
        "refusal preserves installed program identities"
    );
    assert_eq!(context.submission().census().snapshot().total(), census);
    frame(&mut renderer, &context);
    let after = read_rgba8(&context, &renderer.scene_mut().gbuffer_texture(0).unwrap());
    assert_eq!(
        after, before,
        "refused programs leave every G-buffer pixel intact"
    );
}
