//! Depth-prefix plans in the memo: stable pass IDs, and a changed declared order.
use super::*;
use worldrunner_render_post::PassEntry;

#[test]
fn prefix_ids_keep_order_and_memo_hits_when_opaque_and_optional_passes_change() {
    let targets = prefix_targets();
    let check = |mut passes: Vec<PassDeclaration>, ids: &[u32], expected: &[PassEntry]| {
        for &index in ids {
            let mut spec = prefix_spec();
            spec.id = game_id("prefix draw", index);
            place_prefix(&targets, &spec, &mut passes).unwrap();
        }
        let actual: Vec<_> = passes.iter().map(PassDeclaration::entry).collect();
        assert_eq!(actual, expected);
        assert_eq!(targets.plan_computations(), 3);
        assert_eq!(targets.plan_memo().retained_plans(), 3);
    };

    let depth = PassEntry::new(PassSlot::DepthNormalPrepass);
    let scene = PassEntry::new(PassSlot::Opaque);
    let first = PassEntry::new(PassSlot::Game(game_id("prefix draw", 7)));
    let middle = PassEntry::new(PassSlot::Game(game_id("prefix draw", 2)));
    let last = PassEntry::new(PassSlot::Game(game_id("prefix draw", 11)));
    let all = [7, 2, 11];
    let full = [depth, scene, first, middle, last];
    check(vec![prepass()], &all, &[depth, first, middle, last]);
    check(vec![prepass(), opaque()], &all, &full);
    check(
        vec![prepass(), opaque()],
        &[7, 11],
        &[depth, scene, first, last],
    );
    check(vec![prepass(), opaque()], &all, &full);

    // Only the last pass changes the features it follows: one new plan, then a hit.
    for _ in 0..2 {
        let mut passes = vec![prepass(), opaque()];
        for index in all {
            let mut spec = prefix_spec();
            spec.id = game_id("prefix draw", index);
            if index == 11 {
                spec = spec.over(FEATURE);
            }
            place_prefix(&targets, &spec, &mut passes).unwrap();
        }
        let actual: Vec<_> = passes.iter().map(PassDeclaration::entry).collect();
        assert_eq!(actual, full);
        let over: Vec<_> = passes[2..]
            .iter()
            .map(|pass| pass.game.as_ref().unwrap().over.clone())
            .collect();
        assert_eq!(over, [vec![], vec![], vec![FEATURE]]);
        assert_eq!(targets.plan_computations(), 4);
        assert_eq!(targets.plan_memo().retained_plans(), 3);
    }
}

#[test]
fn changing_a_prefix_declared_order_replaces_the_memoized_game_order() {
    let targets = prefix_targets();
    let base = prefix_spec();
    let mut initial = vec![prepass(), opaque()];
    place_prefix(&targets, &base, &mut initial).unwrap();
    assert!(
        !initial
            .last()
            .unwrap()
            .game
            .as_ref()
            .unwrap()
            .over_stock_gbuffer
    );
    assert_eq!(targets.plan_computations(), 1);
    assert_eq!(targets.plan_memo().retained_plans(), 1);

    let changed = base.clone().over_stock_gbuffer();
    let mut revised = vec![prepass(), opaque()];
    place_prefix(&targets, &changed, &mut revised).unwrap();
    assert!(
        revised
            .last()
            .unwrap()
            .game
            .as_ref()
            .unwrap()
            .over_stock_gbuffer
    );
    assert_eq!(targets.plan_computations(), 2);
    assert_eq!(targets.plan_memo().retained_plans(), 1);

    let mut restored = vec![prepass(), opaque()];
    place_prefix(&targets, &base, &mut restored).unwrap();
    assert!(
        !restored
            .last()
            .unwrap()
            .game
            .as_ref()
            .unwrap()
            .over_stock_gbuffer
    );
    assert_eq!(targets.plan_computations(), 3);
}
