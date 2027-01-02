use super::*;
use glam::Quat;
use worldrunner_world_simulation::presentation::Camera;

use super::super::support::camera;

fn value(detail: &str, key: &str) -> u128 {
    detail
        .split_whitespace()
        .find_map(|part| part.strip_prefix(&format!("{key}=")))
        .unwrap()
        .parse()
        .unwrap()
}

#[test]
fn profiled_mapper_row_splits_adapt_work_without_reordering_existing_counters() {
    let (mut world, drawn) = scene();
    identity_view(&mut world);
    let camera = camera(&mut world, Camera::default(), Vec3::ZERO, Quat::IDENTITY);
    for id in [5, 6] {
        record(
            &mut world,
            OffscreenWork::Cull {
                id,
                camera,
                culling_mask: u32::MAX,
                planes: vec![],
                options: 0,
            },
        );
    }
    let profile = crate::update_timing::Profile::begin().unwrap();
    let _run = flush(&mut world, drawn, &stored([]));
    let (rows, dropped) = profile.finish();
    assert_eq!(dropped, 0);
    let detail = rows
        .iter()
        .find(|row| row.stage == "mapper_counters")
        .and_then(|row| row.detail.as_deref())
        .unwrap();
    let added = [
        "adapt_register_ns",
        "adapt_setup_ns",
        "adapt_records_ns",
        "adapt_cull_ns",
        "adapt_cull_calls",
        "adapt_renderers_ns",
        "adapt_finish_ns",
    ];
    for key in added {
        assert_eq!(detail.matches(&format!("{key}=")).count(), 1, "{detail}");
    }
    assert!(
        value(detail, "adapt_records_ns")
            >= value(detail, "renderer_list_ns")
                + value(detail, "mesh_list_ns")
                + value(detail, "adapt_cull_ns"),
        "{detail}"
    );
    assert_eq!(value(detail, "adapt_cull_calls"), 2);
    let old = [
        "renderer_list_ns",
        "renderer_list_calls",
        "mesh_list_ns",
        "mesh_list_calls",
        "renderers_reused",
        "renderers_remapped",
        "remap_view",
        "remap_mesh",
    ];
    let positions: Vec<_> = old.iter().map(|key| detail.find(key).unwrap()).collect();
    assert!(
        positions.windows(2).all(|pair| pair[0] < pair[1]),
        "{detail}"
    );
}
