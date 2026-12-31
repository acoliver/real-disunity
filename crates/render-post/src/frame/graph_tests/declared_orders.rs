//! Named states, and the orders features declare against each other.
use super::*;

/// Two features that write one target over the snapshots, each declared over the given ones.
fn two_writers(a: &[GameFeatureId], b: &[GameFeatureId]) -> [Vec<GameNode>; 2] {
    [(A, a), (B, b)].map(|(feature, over)| {
        vec![
            pass(id(feature, "write"))
                .at(FrameState::OverSnapshots)
                .writing(&[X])
                .drawn_over(over),
        ]
    })
}

#[test]
fn a_named_state_places_a_colour_writer_among_the_stock_passes() {
    let write = game(A, "write");
    for (state, chain) in [
        (FrameState::UnderOpaque, vec![CELESTIAL, write, OPAQUE]),
        (FrameState::OverOpaque, vec![OPAQUE, write, CONTOUR_IDS]),
        (
            FrameState::OverSnapshots,
            vec![DEPTH_SNAPSHOT, write, STOCK_WATER],
        ),
        (
            FrameState::OverTransparency,
            vec![AFTER_WATER_DEPTH, write, REFLECTION_PYRAMID],
        ),
        (FrameState::Final, vec![SCREEN_SPACE, write]),
    ] {
        let features = [vec![pass(id(A, "write")).at(state).writing(&[COLOR])]];
        assert_order(&stock(), &features, &chain);
    }
}

/// The prepass and Opaque only, so no stock pass separates the states after Opaque.
fn sparse_stock() -> Vec<StockNode> {
    let mut stock = stock();
    stock.retain(|node| {
        matches!(
            node.entry.slot(),
            PassSlot::DepthNormalPrepass | PassSlot::Opaque
        )
    });
    stock
}

#[test]
fn states_keep_their_order_when_no_stock_pass_lies_between_them() {
    let writer = |feature, state| vec![pass(id(feature, "write")).at(state).writing(&[COLOR])];
    let features = [
        vec![prefix_pass(id(TERRAIN, "write")).writing(&[DEPTH])],
        writer(MESH, FrameState::UnderOpaque),
        writer(A, FrameState::OverOpaque),
        writer(B, FrameState::OverSnapshots),
        writer(WATER, FrameState::OverTransparency),
        writer(EXTRA, FrameState::Final),
    ];
    let chain = [
        PREPASS,
        game(TERRAIN, "write"),
        game(MESH, "write"),
        OPAQUE,
        game(A, "write"),
        game(B, "write"),
        game(WATER, "write"),
        game(EXTRA, "write"),
    ];
    assert_order(&sparse_stock(), &features, &chain);
}

#[test]
fn a_read_from_a_later_state_is_refused_when_no_stock_pass_lies_between_them() {
    let features = [
        vec![
            pass(id(A, "read"))
                .at(FrameState::OverOpaque)
                .reading(&[X])
                .writing(&[OWN]),
        ],
        vec![pass(id(B, "write")).at(FrameState::Final).writing(&[X])],
    ];
    let error = GraphError::ReadBeforeWriter {
        reader: game(A, "read"),
        writer: game(B, "write"),
    };
    assert_refused(&sparse_stock(), &features, &error);
}

#[test]
fn a_writer_of_the_frames_colour_or_depth_must_name_a_state() {
    for target in [COLOR, DEPTH] {
        let features = [vec![pass(id(A, "write")).writing(&[target])]];
        let error = GraphError::MissingState(id(A, "write"));
        assert_refused(&stock(), &features, &error);
    }
}

#[test]
fn a_prefix_pass_must_not_name_a_state() {
    let write = prefix_pass(id(A, "write")).writing(&[DEPTH]);
    let features = [vec![write.at(FrameState::UnderOpaque)]];
    let error = GraphError::StateInPrefix(id(A, "write"));
    assert_refused(&stock(), &features, &error);
}

#[test]
fn water_and_construction_without_a_declared_order_are_refused() {
    let features = edited(stranded(), id(CONSTRUCTION, "construction"), |pass| {
        pass.over.clear();
    });
    let error = GraphError::NoOrder {
        first: game(CONSTRUCTION, "construction"),
        second: game(WATER, "water"),
    };
    assert_refused(&stock(), &features, &error);
}

#[test]
fn two_writers_of_one_game_target_need_a_declared_order() {
    let error = GraphError::NoOrder {
        first: game(A, "write"),
        second: game(B, "write"),
    };
    assert_refused(&stock(), &two_writers(&[], &[]), &error);

    let chain = [
        DEPTH_SNAPSHOT,
        game(B, "write"),
        game(A, "write"),
        STOCK_WATER,
    ];
    assert_order(&stock(), &two_writers(&[B], &[]), &chain);
}

#[test]
fn two_features_declared_over_each_other_are_a_cycle() {
    let members = [game(A, "write"), game(B, "write")];
    assert_cycle(&two_writers(&[B], &[A]), &members);
}

#[test]
fn a_cycle_through_a_stock_pass_names_that_pass() {
    let [mut under, over] = two_writers(&[B], &[]);
    under[0].state = Some(FrameState::UnderOpaque);
    let members = [game(A, "write"), OPAQUE, game(B, "write")];
    assert_cycle(&[under, over], &members);
}

#[test]
fn an_order_over_a_feature_with_no_pass_in_the_frame_adds_nothing() {
    let only = prefix_pass(id(MESH, "only"))
        .writing(&[G[0]])
        .drawn_over(&[EXTRA]);
    let chain = [PREPASS, game(MESH, "only"), PYRAMID];
    assert_order(&stock(), &[vec![only]], &chain);
}

#[test]
fn a_prefix_planned_alone_may_name_a_feature_outside_it() {
    let mut features = edited(stranded(), id(MESH, "mesh"), |mesh| mesh.over.push(WATER));
    for passes in &mut features {
        passes.retain(|node| node.prefix);
    }
    let chain = [
        PREPASS,
        game(TERRAIN, "draw"),
        game(MESH, "mesh"),
        game(MESH, "products"),
        PYRAMID,
    ];
    assert_order(&stock(), &features, &chain);
}

#[test]
fn an_order_the_named_state_contradicts_is_refused() {
    let look = pass(id(EXTRA, "look"))
        .at(FrameState::UnderOpaque)
        .reading(&[G[0], DEPTH])
        .writing(&[OWN])
        .drawn_over(&[WATER]);
    let error = GraphError::OrderNotMet {
        pass: id(EXTRA, "look"),
        feature: WATER,
    };
    assert_refused(&stock(), &stranded_with(vec![look]), &error);
}

#[test]
fn a_colour_reader_over_the_snapshots_cannot_be_declared_over_the_reflections() {
    let tint = |over: &[GameFeatureId]| {
        stranded_with(vec![
            pass(id(EXTRA, "tint"))
                .at(FrameState::OverSnapshots)
                .reading(&[COLOR])
                .writing(&[OWN])
                .drawn_over(over),
        ])
    };
    let error = GraphError::OrderNotMet {
        pass: id(EXTRA, "tint"),
        feature: REFLECTIONS,
    };
    let all = [WATER, CONSTRUCTION, REFLECTIONS];
    assert_refused(&stock(), &tint(&all), &error);

    let chain = [
        game(WATER, "water"),
        game(CONSTRUCTION, "construction"),
        game(EXTRA, "tint"),
        STOCK_WATER,
        game(REFLECTIONS, "composite"),
    ];
    assert_order(&stock(), &tint(&all[..2]), &chain);
}

/// Guard: the stub already prints IDs this way.
#[test]
fn a_pass_id_prints_its_feature_its_pass_and_a_repeat_index() {
    assert_eq!(id(TERRAIN, "draw").to_string(), "terrain/draw");
    assert_eq!(repeated(TERRAIN, "draw", 2).to_string(), "terrain/draw#2");
    assert_eq!(game(TERRAIN, "draw").to_string(), "terrain/draw");
}

#[test]
fn a_pass_declared_over_its_own_feature_keeps_the_listed_order() {
    let features = [vec![
        pass(id(A, "first"))
            .at(FrameState::OverSnapshots)
            .writing(&[X]),
        pass(id(A, "second"))
            .at(FrameState::OverSnapshots)
            .reading(&[X])
            .writing(&[OWN])
            .drawn_over(&[A]),
    ]];
    let chain = [
        DEPTH_SNAPSHOT,
        game(A, "first"),
        game(A, "second"),
        STOCK_WATER,
    ];
    assert_order(&stock(), &features, &chain);
}

#[test]
fn cycle_error_reports_only_the_component_of_the_smallest_cyclic_pass() {
    let a = pass(id(A, "cycle")).writing(&[X]).drawn_over(&[B]);
    let b = pass(id(B, "cycle")).writing(&[X]).drawn_over(&[A]);
    let other_a = pass(id(EXTRA, "cycle"))
        .writing(&[OWN])
        .drawn_over(&[WATER]);
    let other_b = pass(id(WATER, "cycle"))
        .writing(&[OWN])
        .drawn_over(&[EXTRA]);
    let features = [vec![a], vec![b], vec![other_a], vec![other_b]];
    let error = GraphError::Cycle(vec![game(A, "cycle"), game(B, "cycle")]);
    assert_refused(&stock(), &features, &error);
}

#[test]
fn unordered_stock_and_game_writers_of_a_gbuffer_target_are_refused() {
    let game_pass = pass(id(A, "gbuffer")).writing(&[ALBEDO]);
    let error = GraphError::NoOrder {
        first: GBUFFER,
        second: game(A, "gbuffer"),
    };
    assert_refused(&stock_with_deferred_gbuffer(), &[vec![game_pass]], &error);
}

#[test]
fn an_existing_edge_orders_stock_and_game_writers_of_a_gbuffer_target() {
    let game_pass = prefix_pass(id(A, "gbuffer"))
        .writing(&[ALBEDO])
        .over_stock_gbuffer();
    let chain = [PREPASS, GBUFFER, game(A, "gbuffer"), PYRAMID];
    assert_order(&stock_with_deferred_gbuffer(), &[vec![game_pass]], &chain);
}

#[test]
fn over_orders_same_state_frame_colour_and_depth_writers() {
    let first = pass(id(A, "colour"))
        .at(FrameState::OverSnapshots)
        .writing(&[COLOR]);
    let second = pass(id(B, "depth"))
        .at(FrameState::OverSnapshots)
        .writing(&[DEPTH])
        .drawn_over(&[A]);
    assert_order(
        &stock(),
        &[vec![first], vec![second]],
        &[
            DEPTH_SNAPSHOT,
            game(A, "colour"),
            game(B, "depth"),
            STOCK_WATER,
        ],
    );
}

/// EXTRA fills OWN before the reader, so the read itself is satisfied. Only the declared order over
/// A fails, because A writes OWN after the reader.
#[test]
fn over_must_be_met_for_each_resource_written_by_the_named_feature() {
    let write = |feature, name, state, target| pass(id(feature, name)).at(state).writing(&[target]);
    let reader = |over: &[GameFeatureId]| {
        [
            vec![
                write(A, "early", FrameState::UnderOpaque, X),
                write(A, "late", FrameState::Final, OWN),
            ],
            vec![write(EXTRA, "fill", FrameState::UnderOpaque, OWN)],
            vec![
                pass(id(B, "reader"))
                    .at(FrameState::OverSnapshots)
                    .reading(&[X, OWN])
                    .drawn_over(over),
            ],
        ]
    };
    let error = GraphError::OrderNotMet {
        pass: id(B, "reader"),
        feature: A,
    };
    assert_refused(&stock(), &reader(&[A]), &error);

    let chain = [
        game(EXTRA, "fill"),
        OPAQUE,
        game(B, "reader"),
        STOCK_WATER,
        game(A, "late"),
    ];
    assert_order(&stock(), &reader(&[]), &chain);
}

#[test]
fn a_stock_node_with_a_game_slot_returns_a_typed_graph_error() {
    let entry = PassEntry::new(PassSlot::Game(id(A, "bad stock")));
    let stock = [StockNode {
        entry,
        pre_alpha_reflections: false,
        reads: Vec::new(),
        writes: Vec::new(),
    }];
    let input = GraphInput {
        stock: &stock,
        game: &[],
        color: None,
        depth: None,
        kept: &[],
    };
    assert_eq!(order(&input), Err(GraphError::InvalidStockSlot(entry)));
}

#[test]
fn an_order_over_a_feature_that_also_draws_in_a_later_state_is_met_by_its_earlier_pass() {
    let write = |feature, name, state| pass(id(feature, name)).at(state).writing(&[X]);
    let features = [
        vec![
            write(A, "early", FrameState::UnderOpaque),
            write(A, "late", FrameState::Final),
        ],
        vec![write(B, "between", FrameState::OverSnapshots).drawn_over(&[A])],
    ];
    let chain = [
        game(A, "early"),
        OPAQUE,
        game(B, "between"),
        STOCK_WATER,
        game(A, "late"),
    ];
    assert_order(&stock(), &features, &chain);
}
