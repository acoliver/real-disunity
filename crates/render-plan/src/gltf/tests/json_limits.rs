use super::*;

#[test]
fn node_reference_lists_longer_than_the_node_table_are_invalid() {
    for json in [
        br#"{"scenes":[{"n\u006fdes":[0,0]}],"n\u006fdes":[{}]}"#.as_slice(),
        br#"{"nodes":[{}],"scenes":[{"nodes":[0,0]}]}"#,
        br#"{"scenes":[{"nodes":[0]}]}"#,
        br#"{"nodes":[{"children":[0,0]}]}"#,
    ] {
        let error = json_scan::scan(json, GltfLimits::default())
            .unwrap()
            .finish(json)
            .unwrap_err();
        let message = match error {
            GltfError::Invalid(reason) => reason,
            other => panic!("{json:?}: {other}"),
        };
        assert!(
            message.contains("list exceeds the node table"),
            "{json:?}: {message}"
        );
    }
    let json = br#"{"scenes":[{"nodes":[0]}],"nodes":[{}]}"#;
    json_scan::scan(json, GltfLimits::default())
        .unwrap()
        .finish(json)
        .unwrap();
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
fn small_objects_exceed_shared_json_byte_budget_before_item_ceiling() {
    // Each entry charges four items: the array slot, object, member and value.
    let mut json = String::from(r#"{"asset":{"version":"2.0"},"extras":["#);
    json.push_str(&r#"{"x":0},"#.repeat(319_999));
    json.push_str(r#"{"x":0}]}"#);
    assert!(matches!(
        json_scan::scan(json.as_bytes(), GltfLimits::default()),
        Err(GltfError::Limit {
            resource: "JSON encoded, object and typed record bytes",
            limit
        }) if limit == 232 * 1024 * 1024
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

#[test]
fn reserved_json_keys_are_rejected_at_every_object_depth() {
    for json in [
        br#"{"asset":{"version":"2.0","$serde_json::private::RawValue":null}}"#.as_slice(),
        br#"{"asset":{"version":"2.0","\u0024serde_json::private::RawValue":null}}"#,
        br#"{"asset":{"version":"2.0"},"extras":{"nested":[{"$serde_json::private::RawValue":null}]}}"#,
        br#"{"$serde_json::private::RawValue":null,"asset":{"version":"2.0"}}"#,
        br#"{"asset":{"version":"2.0"},"$serde_json::private::Number":null}"#,
    ] {
        assert!(matches!(
            load_glb(&glb(json, &[]), GltfOptions::default()),
            Err(GltfError::Invalid(reason)) if reason.contains("reserved JSON object key")
        ), "{json:?}");
    }
    let json = br#"{"asset":{"version":"2.0"},"extras":{"text":"$serde_json::private::RawValue"}}"#;
    load_glb(&glb(json, &[]), GltfOptions::default()).unwrap();
}

#[test]
fn loader_rejects_json_limits_above_the_hard_ceilings() {
    let bytes = triangle_glb();
    for (limits, label, expected_ceiling) in [
        (
            GltfLimits {
                max_json_bytes: usize::MAX,
                ..GltfLimits::default()
            },
            "JSON bytes",
            MAX_JSON_BYTES,
        ),
        (
            GltfLimits {
                max_json_items: usize::MAX,
                ..GltfLimits::default()
            },
            "JSON items",
            MAX_JSON_ITEMS,
        ),
        (
            GltfLimits {
                max_json_depth: usize::MAX,
                ..GltfLimits::default()
            },
            "JSON nesting depth",
            MAX_JSON_DEPTH,
        ),
    ] {
        assert!(matches!(
            load_glb(&bytes, GltfOptions { limits, ..GltfOptions::default() }),
            Err(GltfError::InvalidLimits { resource, requested: usize::MAX, ceiling }) if resource == label && ceiling == expected_ceiling
        ));
    }
}

#[test]
fn stock_minor_unsupported_version_precedes_2x_structure_errors() {
    for json in [
        br#"{"buffers":[{},{}],"asset":{"version":"3.0"}}"#.as_slice(),
        br#"{"scenes":[{"nodes":[0]}],"asset":{"version":"3.0"}}"#,
        br#"{"nodes":[{"children":[0,0]}],"asset":{"version":"3.0"}}"#,
        br#"{"$serde_json::private::RawValue":null,"asset":{"version":"3.0"}}"#,
    ] {
        assert_unsupported(load_glb(&glb(json, &[]), GltfOptions::default()), "version");
    }
}

#[test]
fn default_json_limits_admit_sixty_thousand_trs_nodes() {
    let mut json = String::from(r#"{"asset":{"version":"2.0"},"nodes":["#);
    for index in 0..60_000 {
        if index != 0 {
            json.push(',');
        }
        json.push_str(r#"{"translation":[0,0,0],"rotation":[0,0,0,1],"scale":[1,1,1]}"#);
    }
    json.push_str("]}");
    let asset = load_glb(&glb(json.as_bytes(), &[]), GltfOptions::default()).unwrap();
    assert_eq!(asset.nodes().len(), 60_000);
}

#[test]
fn json_limit_options_accept_exact_ceilings() {
    let limits = GltfLimits {
        max_json_bytes: MAX_JSON_BYTES,
        max_json_items: MAX_JSON_ITEMS,
        max_json_depth: MAX_JSON_DEPTH,
        ..GltfLimits::default()
    };
    let bytes = triangle_glb();
    let load = |limits| {
        load_glb(
            &bytes,
            GltfOptions {
                limits,
                ..GltfOptions::default()
            },
        )
    };
    load(limits).unwrap();
    for (limits, expected, cap) in [
        (
            GltfLimits {
                max_json_bytes: MAX_JSON_BYTES + 1,
                ..limits
            },
            "JSON bytes",
            MAX_JSON_BYTES,
        ),
        (
            GltfLimits {
                max_json_items: MAX_JSON_ITEMS + 1,
                ..limits
            },
            "JSON items",
            MAX_JSON_ITEMS,
        ),
        (
            GltfLimits {
                max_json_depth: MAX_JSON_DEPTH + 1,
                ..limits
            },
            "JSON nesting depth",
            MAX_JSON_DEPTH,
        ),
    ] {
        assert!(
            matches!(load(limits), Err(GltfError::InvalidLimits { resource, requested, ceiling }) if resource == expected && requested == cap + 1 && ceiling == cap)
        );
    }
}

#[test]
fn extras_of_any_json_type_are_ignored_at_every_record_depth() {
    use serde_json::json;
    for extra in [json!("x"), json!(7), json!(null), json!([1]), json!(true)] {
        let bytes = super::hardening::edit_glb(&triangle_glb(), |doc, _| {
            doc["extras"] = extra.clone();
            doc["nodes"][0]["extras"] = extra.clone();
            doc["meshes"][0]["primitives"][0]["extras"] = extra.clone();
            doc["materials"] = json!([{ "extras": extra }]);
        });
        load_glb(&bytes, GltfOptions::default()).unwrap_or_else(|error| panic!("{extra}: {error}"));
    }
}
