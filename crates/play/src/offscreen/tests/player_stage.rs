//! The synthetic blit stages as a compiled player stage writes them. render-program's synthetic
//! `BLIT` takes the blit quad's position as its clip position; every vertex stage the Old World
//! player compiles negates its clip Y as well, and the engine's blit quad is built for that. The
//! play tests blit through this copy, so a blit's rows come out as they do in the game.

use worldrunner_render_program::unity::synthetic::shaders::{
    BLIT, blit_parameters, no_cull, variant,
};
use worldrunner_render_program::unity::synthetic::{
    PassSpec, SyntheticShader, shader as synthetic_shader,
};

const PASSED_THROUGH: &str = "out.position = vec4<f32>(position.xy, 0.0, 1.0);";
const NEGATED: &str = "out.position = vec4<f32>(position.x, -position.y, 0.0, 1.0);";

/// `wgsl`, whose vertex stage is `BLIT`'s, with the stage's clip Y negated.
pub(super) fn player_stage(wgsl: &str) -> String {
    assert!(
        wgsl.contains(PASSED_THROUGH),
        "the synthetic blit stage no longer writes its position as expected"
    );
    wgsl.replace(PASSED_THROUGH, NEGATED)
}

/// render-program's three blit passes (tint, texel size, inversion) through the player's stage;
/// their source is the texture property `main`.
pub(super) fn player_blit_passes(main: &str) -> SyntheticShader {
    let wgsl = player_stage(BLIT);
    no_cull(synthetic_shader(
        &[],
        &["fs_main", "fs_texel", "fs_inverted"].map(|fragment| PassSpec {
            tags: Vec::new(),
            variants: vec![variant(&[], &wgsl, fragment, blit_parameters(main))],
        }),
    ))
}
