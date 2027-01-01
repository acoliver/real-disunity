//! The declared material inputs a game names from outside this crate.
use std::sync::Arc;
use worldrunner_render_program::binding::EngineSemantic;
use worldrunner_render_program::module::StageSource;
use worldrunner_render_scene::{
    FrameConstantBlock, GameImportSource, GameMaterialImports, GameMaterialInputUpdate,
    GameMaterialProgram, GameStageSources,
};

const SOURCE: &str = "
@vertex fn vs() -> @builtin(position) vec4<f32> { return vec4<f32>(0.0); }
@fragment fn fs() -> @location(0) vec4<f32> { return vec4<f32>(1.0); }
";

#[test]
fn a_game_declares_imports_and_constant_blocks_and_names_their_updates() {
    let source = StageSource::Wgsl(Arc::from(SOURCE));
    let stages = GameStageSources::from_shared(&source, "vs", "fs", None).unwrap();
    let semantic = EngineSemantic::named("game.wind");
    let mut imports = GameMaterialImports::default();
    let replaced = imports.insert(semantic.clone(), GameImportSource::FrameConstants(3));
    assert_eq!(replaced, None);
    let mut program = GameMaterialProgram::new(0, stages).with_imports(1, imports);
    program.frame_constants = vec![FrameConstantBlock {
        index: 3,
        bytes: 16,
    }];

    assert_eq!(
        program.imports[&1].get(&semantic),
        Some(GameImportSource::FrameConstants(3))
    );
    let update = GameMaterialInputUpdate::FrameConstants {
        block: program.frame_constants[0].index,
        bytes: Arc::from([0_u8; 16]),
    };
    assert!(matches!(
        update,
        GameMaterialInputUpdate::FrameConstants { block: 3, .. }
    ));
}
