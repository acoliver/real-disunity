//! Reads of targets with several writers, with later writers, or with none in the frame.
use super::*;

/// A pass that reads the G-buffer and the depth at a state, and writes only its own target.
fn look(feature: GameFeatureId, state: FrameState) -> GameNode {
    pass(id(feature, "look"))
        .at(state)
        .reading(&[G[0], DEPTH])
        .writing(&[ResourceRef::new(feature.0)])
}

/// A prefix pass that reads `read`, and another feature's pass that writes `write` later.
fn early_read(read: ResourceRef, write: ResourceRef) -> [Vec<GameNode>; 2] {
    [
        vec![prefix_pass(id(A, "read")).reading(&[read]).writing(&[OWN])],
        vec![
            pass(id(B, "write"))
                .at(FrameState::OverSnapshots)
                .writing(&[write]),
        ],
    ]
}

#[test]
fn the_light_state_alone_keeps_it_before_opaque_and_water() {
    let features = without_pass(stranded(), id(MESH, "composite"));
    let chain = [
        CELESTIAL,
        game(MESH, "light"),
        OPAQUE,
        game(WATER, "water"),
        game(CONSTRUCTION, "construction"),
    ];
    assert_order(&stock(), &features, &chain);
}

#[test]
fn a_light_pass_with_neither_state_nor_composite_is_refused() {
    let features = without_pass(stranded(), id(MESH, "composite"));
    let features = edited(features, id(MESH, "light"), |light| light.state = None);
    let error = GraphError::OpenRead {
        reader: game(MESH, "light"),
        writer: OPAQUE,
    };
    assert_refused(&stock(), &features, &error);
}

#[test]
fn reflection_kernels_without_a_state_leave_the_reflection_reads_open() {
    let features = edited(stranded(), id(REFLECTIONS, "kernels"), |kernels| {
        kernels.state = None;
    });
    let error = GraphError::OpenRead {
        reader: game(REFLECTIONS, "apply"),
        writer: game(CONSTRUCTION, "construction"),
    };
    assert_refused(&stock(), &features, &error);
}

#[test]
fn a_prefix_read_of_a_target_written_after_the_prefix_names_both_passes() {
    let mut features = stranded();
    features[0].push(
        prefix_pass(id(TERRAIN, "late"))
            .reading(&[RADIANCE])
            .writing(&[OWN]),
    );
    let error = GraphError::ReadBeforeWriter {
        reader: game(TERRAIN, "late"),
        writer: game(REFLECTIONS, "kernels"),
    };
    assert_refused(&stock(), &features, &error);
}

#[test]
fn a_reader_outside_the_prefix_follows_the_only_writer() {
    let features = [
        vec![pass(id(A, "read")).reading(&[X]).writing(&[OWN])],
        vec![
            pass(id(B, "write"))
                .at(FrameState::OverSnapshots)
                .writing(&[X]),
        ],
    ];
    let chain = [DEPTH_SNAPSHOT, game(B, "write"), STOCK_WATER];
    assert_order(&stock(), &features, &chain);
    assert_order(&stock(), &features, &[game(B, "write"), game(A, "read")]);
}

#[test]
fn a_later_write_to_another_layer_or_mip_leaves_a_kept_read_in_the_prefix() {
    let chain = [
        PREPASS,
        game(A, "read"),
        PYRAMID,
        DEPTH_SNAPSHOT,
        game(B, "write"),
        STOCK_WATER,
    ];
    for write in [ResourceRef { layer: 1, ..X }, ResourceRef { mip: 1, ..X }] {
        assert_order_keeping(&stock(), &early_read(X, write), &[X], &chain);

        let error = GraphError::NoContents {
            reader: game(A, "read"),
            resource: X,
        };
        assert_refused(&stock(), &early_read(X, write), &error);
    }
}

#[test]
fn a_later_write_to_the_same_layer_and_mip_is_refused_whatever_its_version() {
    let error = GraphError::ReadBeforeWriter {
        reader: game(A, "read"),
        writer: game(B, "write"),
    };
    for write in [X, ResourceRef { version: 1, ..X }] {
        assert_refused_keeping(&stock(), &early_read(X, write), &[X], &error);
    }
}

#[test]
fn a_read_nobody_writes_needs_contents_kept_from_an_earlier_frame() {
    let features = [vec![
        prefix_pass(id(A, "read")).reading(&[X]).writing(&[OWN]),
    ]];
    let error = GraphError::NoContents {
        reader: game(A, "read"),
        resource: X,
    };
    assert_refused(&stock(), &features, &error);

    let chain = [PREPASS, game(A, "read"), PYRAMID];
    assert_order_keeping(&stock(), &features, &[X], &chain);
}

#[test]
fn two_features_that_only_read_at_one_state_need_no_declared_order() {
    for (state, before, after) in [
        (FrameState::UnderOpaque, CELESTIAL, OPAQUE),
        (
            FrameState::OverTransparency,
            AFTER_WATER_DEPTH,
            REFLECTION_PYRAMID,
        ),
    ] {
        let mut features = stranded_with(vec![look(A, state)]);
        features.push(vec![look(B, state)]);
        for feature in [A, B] {
            let chain = [before, game(feature, "look"), after];
            assert_order(&stock(), &features, &chain);
        }
    }
}

#[test]
fn a_depth_reader_over_the_snapshots_must_be_declared_over_both_writers() {
    let reader = look(EXTRA, FrameState::OverSnapshots);
    let error = GraphError::OpenRead {
        reader: game(EXTRA, "look"),
        writer: game(CONSTRUCTION, "construction"),
    };
    assert_refused(&stock(), &stranded_with(vec![reader.clone()]), &error);

    let declared = reader.drawn_over(&[WATER, CONSTRUCTION]);
    let chain = [
        game(WATER, "water"),
        game(CONSTRUCTION, "construction"),
        game(EXTRA, "look"),
        STOCK_WATER,
    ];
    assert_order(&stock(), &stranded_with(vec![declared]), &chain);
}

#[test]
fn one_writer_reads_place_a_reader_between_two_writers_without_declared_order() {
    let features = [
        vec![
            pass(id(A, "x-under"))
                .at(FrameState::UnderOpaque)
                .writing(&[X]),
        ],
        vec![
            pass(id(B, "before"))
                .at(FrameState::OverOpaque)
                .writing(&[ResourceRef::new("y")]),
        ],
        vec![
            pass(id(EXTRA, "reader"))
                .reading(&[X, ResourceRef::new("y")])
                .writing(&[ResourceRef::new("z")]),
        ],
        vec![
            pass(id(WATER, "after"))
                .at(FrameState::OverOpaque)
                .reading(&[ResourceRef::new("z")]),
        ],
        vec![
            pass(id(CONSTRUCTION, "x-over"))
                .at(FrameState::OverSnapshots)
                .writing(&[X]),
        ],
    ];
    let chain = [
        game(A, "x-under"),
        game(B, "before"),
        game(EXTRA, "reader"),
        game(WATER, "after"),
        game(CONSTRUCTION, "x-over"),
    ];
    assert_order(&stock(), &features, &chain);
}

#[test]
fn a_kept_read_may_precede_its_own_features_writer() {
    let features = [vec![
        pass(id(A, "read")).reading(&[X]),
        pass(id(A, "write")).writing(&[X]),
    ]];
    assert_order_keeping(
        &stock(),
        &features,
        &[X],
        &[game(A, "read"), game(A, "write")],
    );
    let error = GraphError::ReadBeforeWriter {
        reader: game(A, "read"),
        writer: game(A, "write"),
    };
    assert_refused(&stock(), &features, &error);
}

#[test]
fn two_passes_that_each_read_what_the_other_writes_are_a_cycle() {
    let features = [
        vec![pass(id(A, "pass")).reading(&[X]).writing(&[OWN])],
        vec![pass(id(B, "pass")).reading(&[OWN]).writing(&[X])],
    ];
    let error = GraphError::Cycle(vec![game(A, "pass"), game(B, "pass")]);
    assert_refused(&stock(), &features, &error);
}
