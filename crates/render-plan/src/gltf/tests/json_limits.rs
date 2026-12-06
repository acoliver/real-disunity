use super::*;

#[test]
fn node_reference_lists_are_bounded_by_admitted_nodes_during_preflight() {
    for (json, resource) in [
        (
            br#"{"scenes":[{"n\u006fdes":[0,0]}],"n\u006fdes":[{}]}"#.as_slice(),
            "scene roots",
        ),
        (
            br#"{"nodes":[{}],"scenes":[{"nodes":[0,0]}]}"#,
            "scene roots",
        ),
        (br#"{"scenes":[{"nodes":[0]}]}"#, "scene roots"),
        (br#"{"nodes":[{"children":[0,0]}]}"#, "node children"),
    ] {
        assert!(
            matches!(
                json_scan::scan(json, GltfLimits::default()),
                Err(GltfError::Limit { resource: actual, .. }) if actual == resource
            ),
            "{resource}: {json:?}"
        );
    }
    let json = br#"{"scenes":[{"nodes":[0]}],"nodes":[{}]}"#;
    json_scan::scan(json, GltfLimits::default()).unwrap();
}

#[test]
fn flat_extras_is_bounded_before_building_the_json_tree() {
    let doc = serde_json::json!({"asset":{"version":"2.0"},"extras":vec![0; 4096]});
    let options = GltfOptions {
        limits: GltfLimits {
            max_json_items: 64,
            ..GltfLimits::default()
        },
        ..GltfOptions::default()
    };
    assert!(matches!(
        load_glb(&glb(doc.to_string().as_bytes(), &[]), options),
        Err(GltfError::Limit {
            resource: "JSON items",
            limit: 64
        })
    ));
}

#[test]
fn json_item_budget_counts_values_and_entries_even_in_ignored_objects() {
    let json = br#"{"extensions":{"vendor":{"a":[null, true],"a":{},"b":7}}}"#;
    let mut limits = GltfLimits {
        max_json_items: 15,
        ..GltfLimits::default()
    };
    json_scan::scan(json, limits).unwrap();
    limits.max_json_items -= 1;
    assert!(matches!(
        json_scan::scan(json, limits),
        Err(GltfError::Limit {
            resource: "JSON items",
            limit: 14
        })
    ));
}

#[test]
fn budget_rejects_reservations_over_the_limit_even_with_spare_capacity() {
    let budget = limits::Budget::new("test items", 2);
    let mut values = Vec::with_capacity(4);
    values.push(());
    budget.reserve(&mut values, 1).unwrap();
    assert!(matches!(
        budget.reserve(&mut values, 2),
        Err(GltfError::Limit {
            resource: "test items",
            limit: 2
        })
    ));
}
