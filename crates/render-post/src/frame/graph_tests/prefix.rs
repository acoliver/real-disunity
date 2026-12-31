//! Prefix passes: terrain, decals and mesh share the game's G-buffer, and the stock deferred
//! G-buffer pass runs on one side of each prefix pass.
use super::*;

fn mesh_over(features: Vec<Vec<GameNode>>, over: &[GameFeatureId]) -> Vec<Vec<GameNode>> {
    edited(features, id(MESH, "mesh"), |mesh| mesh.over = over.to_vec())
}

/// A prefix feature that writes one G-buffer target and depth, declared over the mesh only.
fn props() -> Vec<GameNode> {
    vec![
        prefix_pass(id(EXTRA, "props"))
            .writing(&[G[3], DEPTH])
            .drawn_over(&[MESH]),
    ]
}

#[test]
fn mesh_declared_over_terrain_follows_the_draw_of_either_index_bank() {
    for bank in [0, 1] {
        let chain = [
            PREPASS,
            GraphPass::Game(repeated(TERRAIN, "draw", bank)),
            game(MESH, "mesh"),
            PYRAMID,
        ];
        assert_order(&stock(), &with_bank(bank), &chain);
    }
}

#[test]
fn mesh_and_terrain_without_a_declared_order_are_refused_for_either_index_bank() {
    for bank in [0, 1] {
        let error = GraphError::NoOrder {
            first: game(MESH, "mesh"),
            second: GraphPass::Game(repeated(TERRAIN, "draw", bank)),
        };
        assert_refused(&stock(), &mesh_over(with_bank(bank), &[]), &error);
    }
}

#[test]
fn mesh_without_terrain_needs_no_declaration_and_may_keep_it() {
    let chain = [
        PREPASS,
        game(MESH, "mesh"),
        PYRAMID,
        game(MESH, "light"),
        OPAQUE,
    ];
    let features = without(stranded(), TERRAIN);
    assert_order(&stock(), &features, &chain);
    assert_order(&stock(), &mesh_over(features, &[]), &chain);
}

#[test]
fn decals_run_between_terrain_and_mesh_and_before_water_and_construction() {
    let chain = [
        game(TERRAIN, "draw"),
        game(DECALS, "decals"),
        game(MESH, "mesh"),
        PYRAMID,
        game(WATER, "water"),
        game(CONSTRUCTION, "construction"),
    ];
    assert_order(&stock(), &stranded_with(decals()), &chain);
}

#[test]
fn decals_without_the_mesh_feature_still_run_before_water_and_construction() {
    let chain = [
        game(TERRAIN, "draw"),
        game(DECALS, "decals"),
        PYRAMID,
        game(WATER, "water"),
        game(CONSTRUCTION, "construction"),
    ];
    let features = without(stranded_with(decals()), MESH);
    assert_order(&stock(), &features, &chain);
}

#[test]
fn a_mesh_that_names_only_terrain_is_refused_with_decals() {
    let error = GraphError::NoOrder {
        first: game(DECALS, "decals"),
        second: game(MESH, "mesh"),
    };
    let features = mesh_over(stranded_with(decals()), &[TERRAIN]);
    assert_refused(&stock(), &features, &error);
}

#[test]
fn a_mesh_that_names_only_decals_is_refused_without_them() {
    let error = GraphError::NoOrder {
        first: game(MESH, "mesh"),
        second: game(TERRAIN, "draw"),
    };
    assert_refused(&stock(), &mesh_over(stranded(), &[DECALS]), &error);
}

#[test]
fn decals_without_terrain_read_the_gbuffer_before_every_writer_and_are_refused() {
    let error = GraphError::ReadBeforeWriter {
        reader: game(DECALS, "decals"),
        writer: game(CONSTRUCTION, "construction"),
    };
    let features = without(stranded_with(decals()), TERRAIN);
    assert_refused(&stock(), &features, &error);
}

#[test]
fn a_prefix_feature_declared_over_mesh_also_follows_the_decals() {
    let mut features = stranded_with(decals());
    features.push(props());
    let chain = [
        game(TERRAIN, "draw"),
        game(DECALS, "decals"),
        game(MESH, "mesh"),
        game(EXTRA, "props"),
        PYRAMID,
    ];
    assert_order(&stock(), &features, &chain);
}

#[test]
fn a_prefix_feature_declared_over_an_absent_mesh_has_no_order_with_terrain() {
    let mut features = without(stranded_with(decals()), MESH);
    features.push(props());
    let error = GraphError::NoOrder {
        first: game(EXTRA, "props"),
        second: game(TERRAIN, "draw"),
    };
    assert_refused(&stock(), &features, &error);
}

#[test]
fn a_prefix_pass_that_reads_what_only_the_stock_gbuffer_writes_runs_after_that_pass() {
    let features = [
        vec![prefix_pass(id(A, "depth")).writing(&[DEPTH])],
        vec![
            prefix_pass(id(B, "normals"))
                .reading(&[ALBEDO])
                .writing(&[NORMALS]),
        ],
    ];
    let chain = [
        PREPASS,
        game(A, "depth"),
        GBUFFER,
        game(B, "normals"),
        PYRAMID,
    ];
    assert_order(&stock_with_deferred_gbuffer(), &features, &chain);
}

#[test]
fn a_prefix_pass_that_writes_a_stock_gbuffer_colour_declares_when_it_follows_that_pass() {
    let writer = prefix_pass(id(A, "albedo")).writing(&[ALBEDO]);
    let before = [PREPASS, game(A, "albedo"), GBUFFER, PYRAMID];
    let after = [GBUFFER, game(A, "albedo"), PYRAMID];
    let stock = stock_with_deferred_gbuffer();
    assert_order(&stock, &[vec![writer.clone()]], &before);
    assert_order(&stock, &[vec![writer.over_stock_gbuffer()]], &after);
}

/// Terrain and decals fill the targets the stock pass then loads and draws its meshes into;
/// the cards draw over those meshes.
#[test]
fn game_passes_share_the_stock_gbuffer_targets_on_both_sides_of_that_pass() {
    let shared = [G[0], G[1], G[2], G[3], DEPTH];
    let mut stock = stock();
    stock.push(stock_pass(PassSlot::DeferredGbuffer, &[], &shared));
    let features = [
        vec![prefix_pass(id(TERRAIN, "draw")).writing(&shared)],
        vec![
            prefix_pass(id(DECALS, "decals"))
                .reading(&[G[3], DEPTH])
                .writing(&G[..3])
                .drawn_over(&[TERRAIN]),
        ],
        vec![
            prefix_pass(id(MESH, "cards"))
                .writing(&shared)
                .over_stock_gbuffer(),
            prefix_pass(id(MESH, "products"))
                .reading(&G)
                .writing(&[NORMALS]),
        ],
        vec![
            pass(id(EXTRA, "light"))
                .reading(&G)
                .writing(&[X])
                .at(FrameState::UnderOpaque),
        ],
    ];
    let chain = [
        PREPASS,
        game(TERRAIN, "draw"),
        game(DECALS, "decals"),
        GBUFFER,
        game(MESH, "cards"),
        game(MESH, "products"),
        PYRAMID,
        game(EXTRA, "light"),
        OPAQUE,
    ];
    assert_order(&in_stock_order(stock), &features, &chain);
}

#[test]
fn a_declaration_over_an_absent_stock_gbuffer_changes_nothing() {
    let features = [vec![
        prefix_pass(id(A, "cards"))
            .writing(&[G[0], DEPTH])
            .over_stock_gbuffer(),
    ]];
    assert_order(&stock(), &features, &[PREPASS, game(A, "cards"), PYRAMID]);
}

#[test]
fn a_prefix_pass_that_reads_from_one_after_the_stock_gbuffer_runs_after_it_too() {
    let features = [
        vec![
            prefix_pass(id(A, "albedo"))
                .writing(&[ALBEDO, OWN])
                .over_stock_gbuffer(),
        ],
        vec![prefix_pass(id(B, "read")).reading(&[OWN]).writing(&[X])],
    ];
    let chain = [GBUFFER, game(A, "albedo"), game(B, "read"), PYRAMID];
    assert_order(&stock_with_deferred_gbuffer(), &features, &chain);
}

#[test]
fn a_prefix_pass_stays_before_celestial_when_depth_effects_are_absent() {
    let mut stock = stock();
    stock.retain(|node| {
        !matches!(
            node.entry.slot(),
            PassSlot::DepthPyramid(_)
                | PassSlot::OcclusionMetadata(_)
                | PassSlot::Ssao
                | PassSlot::SsaoBlurHorizontal
                | PassSlot::SsaoBlur
        )
    });
    let features = [vec![prefix_pass(id(A, "prefix")).writing(&[X])]];
    assert_order(&stock, &features, &[PREPASS, game(A, "prefix"), CELESTIAL]);
}

#[test]
fn a_prefix_pass_that_reads_the_stock_gbuffer_through_a_pass_outside_the_prefix_follows_it() {
    let features = [
        vec![pass(id(A, "copy")).reading(&[ALBEDO]).writing(&[X])],
        vec![prefix_pass(id(B, "read")).reading(&[X]).writing(&[OWN])],
    ];
    let chain = [GBUFFER, game(A, "copy"), game(B, "read"), PYRAMID];
    assert_order(&stock_with_deferred_gbuffer(), &features, &chain);
}
