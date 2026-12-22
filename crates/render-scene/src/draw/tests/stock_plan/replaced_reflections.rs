//! The stock frame plan of a scene whose reflections a game draws itself. Such a frame plans the
//! passes of the same scene without the reflections: the game's declaration adds no pass, and the
//! stock reflection passes are gone.
use super::water_draws::{Frame, rig_configured};
use super::*;
use crate::compositor::{StockReplacement, declaring_stock};

fn frame(request: Option<SceneSsr>, replaces: StockReplacement) -> Frame {
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = context();
    let mut rig = rig_configured(&context, scene_with(request, false), |settings| {
        settings.game_passes = declaring_stock(replaces);
    });
    rig.frame(0, 0)
}

#[test]
fn gpu_a_replaced_reflection_plans_the_passes_of_a_scene_without_reflections() {
    let without = frame(None, StockReplacement::NONE);
    assert!(!without.passes.is_empty(), "the plain frame has passes");
    let replaced = frame(Some(reflections()), StockReplacement::REFLECTIONS);
    assert_eq!(replaced.passes, without.passes);
}

#[test]
fn gpu_a_stock_reflection_plans_passes_the_replaced_one_does_not() {
    let stock = frame(Some(reflections()), StockReplacement::NONE);
    let without = frame(None, StockReplacement::NONE);
    assert_ne!(
        stock.passes, without.passes,
        "the stock reflections plan passes"
    );
}
