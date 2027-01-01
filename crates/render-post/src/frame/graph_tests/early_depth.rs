//! A prefix pass that reads the depth between two of its writers, as marks that lie only on the
//! terrain do. The orders the features declare decide whose depth it gets. Every case is planned
//! as a whole frame and as a prefix on its own.
use super::*;

/// A prefix feature that reads the depth, writes only its own target, and is declared over `over`.
fn marks(feature: GameFeatureId, over: &[GameFeatureId]) -> Vec<GameNode> {
    vec![
        prefix_pass(id(feature, "marks"))
            .reading(&[DEPTH])
            .writing(&[ResourceRef::new(feature.0)])
            .drawn_over(over),
    ]
}

/// A second prefix feature that writes the depth after the terrain.
fn rocks() -> Vec<GameNode> {
    vec![
        prefix_pass(id(A, "rocks"))
            .writing(&[DEPTH])
            .drawn_over(&[TERRAIN]),
    ]
}

/// Stranded's list and `extra`, with the mesh declared over the terrain and over all of `extra`.
fn under_the_mesh(bank: u32, extra: &[Vec<GameNode>]) -> Vec<Vec<GameNode>> {
    let mut features = edited(with_bank(bank), id(MESH, "mesh"), |mesh| {
        mesh.over
            .extend(extra.iter().flatten().map(|node| node.id.feature));
    });
    features.extend_from_slice(extra);
    features
}

/// `features`, and the prefix passes of `features` alone.
fn frame_and_prefix(features: Vec<Vec<GameNode>>) -> [Vec<Vec<GameNode>>; 2] {
    let mut prefix = features.clone();
    for passes in &mut prefix {
        passes.retain(|node| node.prefix);
    }
    prefix.retain(|passes| !passes.is_empty());
    [features, prefix]
}

#[track_caller]
fn assert_ordered(features: Vec<Vec<GameNode>>, chain: &[GraphPass]) {
    for planned in frame_and_prefix(features) {
        assert_order(&stock(), &planned, chain);
    }
}

#[track_caller]
fn assert_open(features: Vec<Vec<GameNode>>, reader: GraphPass, writer: GraphPass) {
    for planned in frame_and_prefix(features) {
        assert_refused(&stock(), &planned, &GraphError::OpenRead { reader, writer });
    }
}

#[test]
fn a_depth_reader_declared_over_terrain_runs_before_the_mesh_for_either_index_bank() {
    for bank in [0, 1] {
        let chain = [
            PREPASS,
            GraphPass::Game(repeated(TERRAIN, "draw", bank)),
            game(EXTRA, "marks"),
            game(MESH, "mesh"),
            PYRAMID,
        ];
        assert_ordered(under_the_mesh(bank, &[marks(EXTRA, &[TERRAIN])]), &chain);
    }
}

#[test]
fn a_depth_reader_that_does_not_name_the_terrain_is_refused_for_either_index_bank() {
    for bank in [0, 1] {
        let draw = GraphPass::Game(repeated(TERRAIN, "draw", bank));
        let features = under_the_mesh(bank, &[marks(EXTRA, &[])]);
        assert_open(features, game(EXTRA, "marks"), draw);
    }
}

#[test]
fn a_depth_reader_the_mesh_does_not_name_is_refused() {
    let features = stranded_with(marks(EXTRA, &[TERRAIN]));
    assert_open(features, game(EXTRA, "marks"), game(MESH, "mesh"));
}

#[test]
fn a_depth_reader_declared_over_terrain_and_mesh_runs_after_both() {
    let chain = [
        game(TERRAIN, "draw"),
        game(MESH, "mesh"),
        game(EXTRA, "marks"),
        PYRAMID,
    ];
    assert_ordered(stranded_with(marks(EXTRA, &[TERRAIN, MESH])), &chain);
}

#[test]
fn a_second_early_depth_writer_must_be_named_by_the_reader() {
    let unnamed = under_the_mesh(0, &[marks(EXTRA, &[TERRAIN]), rocks()]);
    assert_open(unnamed, game(EXTRA, "marks"), game(A, "rocks"));

    let chain = [
        game(TERRAIN, "draw"),
        game(A, "rocks"),
        game(EXTRA, "marks"),
        game(MESH, "mesh"),
        PYRAMID,
    ];
    let named = under_the_mesh(0, &[marks(EXTRA, &[TERRAIN, A]), rocks()]);
    assert_ordered(named, &chain);
}

/// The reader then gets the prepass depth. A feature that must not draw without the terrain
/// leaves its pass out of the frame.
#[test]
fn a_depth_reader_over_terrain_that_does_not_draw_runs_before_the_mesh() {
    let chain = [PREPASS, game(EXTRA, "marks"), game(MESH, "mesh"), PYRAMID];
    let features = under_the_mesh(0, &[marks(EXTRA, &[TERRAIN])]);
    assert_ordered(without(features.clone(), TERRAIN), &chain);
    assert_ordered(without_pass(features, id(TERRAIN, "draw")), &chain);
}

#[test]
fn a_depth_reader_and_the_mesh_declared_over_each_other_are_a_cycle() {
    let members = [game(EXTRA, "marks"), game(MESH, "mesh")];
    let features = under_the_mesh(0, &[marks(EXTRA, &[TERRAIN, MESH])]);
    for planned in frame_and_prefix(features) {
        assert_cycle(&planned, &members);
    }
}

#[test]
fn each_early_depth_reader_needs_its_own_declaration() {
    let declared = under_the_mesh(0, &[marks(EXTRA, &[TERRAIN]), marks(B, &[TERRAIN])]);
    for reader in [EXTRA, B] {
        let chain = [
            game(TERRAIN, "draw"),
            game(reader, "marks"),
            game(MESH, "mesh"),
        ];
        assert_ordered(declared.clone(), &chain);
    }

    let one_undeclared = under_the_mesh(0, &[marks(EXTRA, &[TERRAIN]), marks(B, &[])]);
    assert_open(one_undeclared, game(B, "marks"), game(TERRAIN, "draw"));
}
