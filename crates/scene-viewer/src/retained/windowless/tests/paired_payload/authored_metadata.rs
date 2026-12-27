use worldrunner_render_scene::draw::{
    DrawCount, EffectEnabled, EffectStatistics, ObjectDraws, ObjectRecording, PassDrawStatistics,
    PassExecution, PassInstallation, ReceiverBinding, ReceiverBindings, ResourceStatistics,
    SceneStatistics, ShadowStatistics, SsaoStatistics, TerrainPageStatistics,
};

const AUTHORED_COMMON: SceneStatistics = SceneStatistics {
    passes: PassDrawStatistics {
        ui: DrawCount {
            calls: 3,
            instances: 3,
        },
        ui_depth_tested: DrawCount {
            calls: 0,
            instances: 0,
        },
        terrain: DrawCount {
            calls: 0,
            instances: 0,
        },
        water: DrawCount {
            calls: 0,
            instances: 0,
        },
        sky: DrawCount {
            calls: 0,
            instances: 0,
        },
        shadow_cascades: [
            DrawCount {
                calls: 0,
                instances: 0,
            },
            DrawCount {
                calls: 0,
                instances: 0,
            },
            DrawCount {
                calls: 0,
                instances: 0,
            },
            DrawCount {
                calls: 0,
                instances: 0,
            },
        ],
        prepass_objects: ObjectDraws {
            meshes: DrawCount {
                calls: 0,
                instances: 0,
            },
            impostors: DrawCount {
                calls: 0,
                instances: 0,
            },
            recording: ObjectRecording::NotRecorded,
        },
        opaque_objects: ObjectDraws {
            meshes: DrawCount {
                calls: 0,
                instances: 0,
            },
            impostors: DrawCount {
                calls: 0,
                instances: 0,
            },
            recording: ObjectRecording::Compacted,
        },
        gbuffer_groups: DrawCount {
            calls: 0,
            instances: 0,
        },
    },
    effects: EffectStatistics {
        shadows: ShadowStatistics {
            installation: PassInstallation::Absent,
            receivers: ReceiverBindings {
                meshes: ReceiverBinding::Unbound,
                terrain: ReceiverBinding::Unbound,
            },
        },
        ssao: SsaoStatistics {
            installation: PassInstallation::Absent,
            enabled: EffectEnabled::Disabled,
            prepass: PassExecution::Skipped,
            receivers: ReceiverBindings {
                meshes: ReceiverBinding::Unbound,
                terrain: ReceiverBinding::Unbound,
            },
        },
    },
    terrain_pages: TerrainPageStatistics {
        requested: 0,
        resident: 0,
        pending: 0,
    },
    terrain_geometry: None,
    textures: ResourceStatistics {
        resident_bytes: 0,
        uploaded_bytes: 0,
    },
    mesh_buffers: ResourceStatistics {
        resident_bytes: 0,
        uploaded_bytes: 0,
    },
    decals_visible: 0,
    decals_total: 0,
};

/// The retained-after-stock route requires independent proof that stock ran first on this resident.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum StatisticsRoute {
    Stock,
    RetainedFreshResident,
    RetainedAfterAuthenticatedStockOnSameResident,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct SceneStatisticsMismatch;

pub(super) fn expected_statistics(route: StatisticsRoute) -> SceneStatistics {
    let mut expected = AUTHORED_COMMON;
    if route == StatisticsRoute::RetainedFreshResident {
        expected.passes.opaque_objects.recording = ObjectRecording::NotRecorded;
    }
    expected
}

/// Compares the complete observed renderer statistics. Route history is a caller prerequisite.
pub(super) fn validate_statistics(
    route: StatisticsRoute,
    observed: &SceneStatistics,
) -> Result<(), SceneStatisticsMismatch> {
    (expected_statistics(route) == *observed)
        .then_some(())
        .ok_or(SceneStatisticsMismatch)
}

#[test]
fn each_typed_route_has_its_complete_authored_statistics() {
    for route in [
        StatisticsRoute::Stock,
        StatisticsRoute::RetainedFreshResident,
        StatisticsRoute::RetainedAfterAuthenticatedStockOnSameResident,
    ] {
        assert_eq!(
            validate_statistics(route, &expected_statistics(route)),
            Ok(())
        );
    }
    assert_ne!(
        expected_statistics(StatisticsRoute::RetainedFreshResident),
        expected_statistics(StatisticsRoute::Stock)
    );
    assert_eq!(
        expected_statistics(StatisticsRoute::RetainedAfterAuthenticatedStockOnSameResident),
        expected_statistics(StatisticsRoute::Stock)
    );
    assert!(
        validate_statistics(
            StatisticsRoute::Stock,
            &expected_statistics(StatisticsRoute::RetainedFreshResident)
        )
        .is_err()
    );
    assert!(
        validate_statistics(
            StatisticsRoute::RetainedFreshResident,
            &expected_statistics(StatisticsRoute::Stock)
        )
        .is_err()
    );
}

fn authored_statistics_mutations(route: StatisticsRoute) -> Vec<SceneStatistics> {
    let mut mutations = Vec::new();

    let mut changed = expected_statistics(route);
    changed.passes.ui.calls += 1;
    mutations.push(changed);
    let mut changed = expected_statistics(route);
    changed.passes.ui.instances += 1;
    mutations.push(changed);
    let mut changed = expected_statistics(route);
    changed.passes.ui_depth_tested.calls += 1;
    mutations.push(changed);
    let mut changed = expected_statistics(route);
    changed.passes.ui_depth_tested.instances += 1;
    mutations.push(changed);
    let mut changed = expected_statistics(route);
    changed.passes.opaque_objects.meshes.calls += 1;
    mutations.push(changed);
    let mut changed = expected_statistics(route);
    changed.passes.opaque_objects.meshes.instances += 1;
    mutations.push(changed);
    let mut changed = expected_statistics(route);
    changed.passes.opaque_objects.impostors.calls += 1;
    mutations.push(changed);
    let mut changed = expected_statistics(route);
    changed.passes.opaque_objects.recording = ObjectRecording::Compacted;
    mutations.push(changed);
    let mut changed = expected_statistics(route);
    changed.textures.uploaded_bytes = 1;
    mutations.push(changed);
    let mut changed = expected_statistics(route);
    changed.mesh_buffers.uploaded_bytes = 1;
    mutations.push(changed);
    let mut changed = expected_statistics(route);
    changed.effects.shadows.installation = PassInstallation::Installed;
    mutations.push(changed);
    let mut changed = expected_statistics(route);
    changed.effects.ssao.enabled = EffectEnabled::Enabled;
    mutations.push(changed);
    let mut changed = expected_statistics(route);
    changed.terrain_pages.requested = 1;
    mutations.push(changed);
    let mut changed = expected_statistics(route);
    changed.terrain_pages.resident = 1;
    mutations.push(changed);
    let mut changed = expected_statistics(route);
    changed.terrain_pages.pending = 1;
    mutations.push(changed);
    let mut changed = expected_statistics(route);
    changed.terrain_geometry =
        Some(worldrunner_render_scene::draw::TerrainGeometryStatistics::Static);
    mutations.push(changed);
    let mut changed = expected_statistics(route);
    changed.decals_visible = 1;
    mutations.push(changed);
    let mut changed = expected_statistics(route);
    changed.decals_total = 1;
    mutations.push(changed);
    mutations
}

#[test]
fn observed_scene_statistics_mutations_are_rejected() {
    let route = StatisticsRoute::RetainedFreshResident;
    let mutations = authored_statistics_mutations(route);

    assert_eq!(mutations.len(), 18);
    assert!(
        mutations
            .iter()
            .all(|observed| validate_statistics(route, observed).is_err())
    );
}
