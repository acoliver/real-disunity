use crate::{FrameState, GameFeatureId, GamePassId, PassDeclaration, PassSlot};

const TEST_FEATURE: GameFeatureId = GameFeatureId::new("render-post-test");

pub(crate) const fn game_slot(pass: &'static str, index: u32) -> PassSlot {
    PassSlot::Game(GamePassId {
        feature: TEST_FEATURE,
        pass,
        index,
    })
}

pub(crate) fn declaration(pass: &'static str, index: u32, state: FrameState) -> PassDeclaration {
    let mut declaration = PassDeclaration::new(game_slot(pass, index));
    declaration.game.as_mut().unwrap().state = Some(state);
    declaration
}

pub(crate) fn prefix_declaration(pass: &'static str, index: u32) -> PassDeclaration {
    let mut declaration = PassDeclaration::new(game_slot(pass, index));
    declaration.game.as_mut().unwrap().prefix = true;
    declaration
}

pub(crate) fn gbuffer_prefix_declaration(pass: &'static str, index: u32) -> PassDeclaration {
    let mut declaration = prefix_declaration(pass, index);
    declaration.game.as_mut().unwrap().over_stock_gbuffer = true;
    declaration
}
