//! Stranded's whole pass list against the order it has today.
use super::*;

/// Today's order, written out by hand.
fn today() -> Vec<GraphPass> {
    let page = |pass, index| GraphPass::Game(repeated(TERRAIN, pass, index));
    vec![
        CASTERS,
        PREPASS,
        game(TERRAIN, "normal"),
        game(TERRAIN, "mip"),
        game(TERRAIN, "fill"),
        page("masks_a", 1),
        page("masks_b", 1),
        page("splat", 1),
        page("masks_a", 2),
        page("masks_b", 2),
        page("splat", 2),
        game(TERRAIN, "draw"),
        game(MESH, "mesh"),
        game(MESH, "products"),
        PYRAMID,
        METADATA,
        SSAO,
        SSAO_BLUR,
        CELESTIAL,
        game(MESH, "light"),
        game(MESH, "composite"),
        OPAQUE,
        CONTOUR_IDS,
        COLOR_SNAPSHOT,
        DEPTH_SNAPSHOT,
        game(WATER, "scene"),
        game(WATER, "water"),
        game(CONSTRUCTION, "construction"),
        STOCK_WATER,
        ALPHA,
        AFTER_WATER_DEPTH,
        game(REFLECTIONS, "kernels"),
        game(REFLECTIONS, "apply"),
        game(REFLECTIONS, "composite"),
        REFLECTION_PYRAMID,
        SCREEN_SPACE,
    ]
}

#[test]
fn the_whole_list_runs_in_todays_order() {
    assert_order(&stock(), &stranded(), &today());
}

#[test]
fn the_list_without_construction_keeps_the_order_of_the_rest() {
    let mut expected = today();
    expected.retain(|pass| *pass != game(CONSTRUCTION, "construction"));
    assert_order(&stock(), &without(stranded(), CONSTRUCTION), &expected);
}

#[test]
fn a_light_pass_without_a_state_is_placed_by_its_composite() {
    let features = edited(stranded(), id(MESH, "light"), |light| light.state = None);
    assert_order(&stock(), &features, &today());
}

#[test]
fn masks_and_splats_that_reuse_the_same_layers_keep_their_listed_order() {
    let page = |pass, index| GraphPass::Game(repeated(TERRAIN, pass, index));
    let chain = [
        page("masks_a", 1),
        page("masks_b", 1),
        page("splat", 1),
        page("masks_a", 2),
        page("masks_b", 2),
        page("splat", 2),
        game(TERRAIN, "draw"),
        PYRAMID,
    ];
    assert_order(&stock(), &[terrain()], &chain);
}

#[test]
fn the_light_reads_the_gbuffer_before_water_and_the_reflections_read_it_after_construction() {
    let chain = [
        CELESTIAL,
        game(MESH, "light"),
        OPAQUE,
        game(WATER, "water"),
        game(CONSTRUCTION, "construction"),
        STOCK_WATER,
        AFTER_WATER_DEPTH,
        game(REFLECTIONS, "kernels"),
        REFLECTION_PYRAMID,
    ];
    assert_order(&stock(), &stranded(), &chain);
}

#[test]
fn stock_reflections_before_alpha_leave_the_games_reflections_after_it() {
    let chain = [
        STOCK_WATER,
        REFLECTION_PYRAMID,
        ALPHA,
        AFTER_WATER_DEPTH,
        game(REFLECTIONS, "kernels"),
        game(REFLECTIONS, "composite"),
        SCREEN_SPACE,
    ];
    assert_order(&stock_with_pre_alpha_reflections(), &stranded(), &chain);
}

#[test]
fn the_light_stays_before_opaque_with_shadows_off_or_kept_from_an_earlier_frame() {
    let chain = [CELESTIAL, game(MESH, "light"), OPAQUE, game(WATER, "water")];
    let stock = stock_without_casters();
    assert_order_keeping(&stock, &stranded(), &[SHADOWS], &chain);

    let shadows_off = edited(stranded(), id(MESH, "light"), |light| {
        light.reads.retain(|read| *read != SHADOWS);
    });
    assert_order(&stock, &shadows_off, &chain);
}

#[test]
fn a_shadow_read_with_no_caster_pass_and_nothing_kept_is_refused() {
    let error = GraphError::NoContents {
        reader: game(MESH, "light"),
        resource: SHADOWS,
    };
    assert_refused(&stock_without_casters(), &stranded(), &error);
}

#[test]
fn planner_reflection_entries_are_early_but_same_role_caller_occurrences_stay_late() {
    use PassSlot::*;

    let mut stock = stock_with_pre_alpha_reflections();
    let alpha = stock
        .iter_mut()
        .find(|node| node.entry == PassEntry::new(TransparentAlpha))
        .unwrap();
    alpha.entry = PassEntry::STOCK_MESH_ALPHA;
    let early_slots = [ReflectionTrace, ReflectionMip(0), ReflectionResolve];
    for slot in early_slots {
        stock.push(StockNode {
            entry: PassEntry::new(slot),
            pre_alpha_reflections: true,
            reads: Vec::new(),
            writes: Vec::new(),
        });
    }
    let late_slots = [
        ReflectionDepthPyramid(0),
        ReflectionTrace,
        ReflectionMip(0),
        ReflectionResolve,
    ];
    for slot in late_slots {
        stock.push(StockNode {
            entry: PassEntry::nth(slot, 7),
            pre_alpha_reflections: false,
            reads: Vec::new(),
            writes: Vec::new(),
        });
    }
    stock = in_stock_order(stock);

    let features = [
        vec![pass(id(A, "late")).at(FrameState::OverTransparency)],
        vec![pass(id(B, "early")).at(FrameState::OverSnapshots)],
    ];
    let chain = [
        DEPTH_SNAPSHOT,
        game(B, "early"),
        STOCK_WATER,
        stock_id(ReflectionDepthPyramid(0)),
        stock_id(ReflectionTrace),
        stock_id(ReflectionMip(0)),
        stock_id(ReflectionResolve),
        GraphPass::Stock(PassEntry::STOCK_MESH_ALPHA),
        AFTER_WATER_DEPTH,
        game(A, "late"),
        GraphPass::Stock(PassEntry::nth(ReflectionDepthPyramid(0), 7)),
        GraphPass::Stock(PassEntry::nth(ReflectionTrace, 7)),
        GraphPass::Stock(PassEntry::nth(ReflectionMip(0), 7)),
        SCREEN_SPACE,
        GraphPass::Stock(PassEntry::nth(ReflectionResolve, 7)),
    ];

    assert_order(&stock, &features, &chain);
}
