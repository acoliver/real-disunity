use std::time::Duration;

use super::{BuildMetrics, ListPlanKind};

#[test]
fn list_plan_exclusive_time_saturates_when_nested_packing_is_larger() {
    let metrics = BuildMetrics::default();
    metrics.record_list_plan(
        ListPlanKind::Mesh,
        Duration::from_nanos(3),
        Duration::from_nanos(8),
    );

    assert_eq!(metrics.mesh_list_plan_ns.get(), Duration::ZERO);
    assert_eq!(metrics.mesh_list_plan_calls.get(), 1);
}
