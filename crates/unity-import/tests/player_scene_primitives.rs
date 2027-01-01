//! Built-in primitive meshes that a player scene's mesh filters reference: each shape plans once,
//! by name, and an object the engine does not generate stays null and is listed.

#[path = "support/player_file.rs"]
mod player_file;
use player_file::{object, ptr, write_file};

use serde_json::{Value as Json, json};
use worldrunner_unity_import::{
    PlanAsset, PrimitiveShape, ScenePlan, player_plan::plan_player_scene,
};
use worldrunner_unity_serialized::{ClassId, script_data::ScriptLayouts, write::ObjectWriter};

const TYPES: [ClassId; 3] = [
    ClassId::GAME_OBJECT,
    ClassId::TRANSFORM,
    ClassId::MESH_FILTER,
];

/// A scene with one object per id, each with a filter that names that object of `external`.
fn plan(external: &str, ids: &[i64]) -> ScenePlan {
    let dir = tempfile::tempdir().unwrap();
    plan_in(dir.path(), external, ids)
}

fn plan_in(dir: &std::path::Path, external: &str, ids: &[i64]) -> ScenePlan {
    let mut objects = Vec::new();
    for (base, id) in (10_i64..).step_by(3).zip(ids) {
        let mut owner = ObjectWriter::new(false);
        owner
            .pptrs(&[ptr(0, base + 1), ptr(0, base + 2)])
            .unwrap()
            .u32(0)
            .string("Prop")
            .unwrap()
            .u16(0)
            .u8(1);
        let mut transform = ObjectWriter::new(false);
        transform
            .pptr(ptr(0, base))
            .floats(&[0.0, 0.0, 0.0, 1.0])
            .floats(&[0.0; 3])
            .floats(&[1.0; 3])
            .pptrs(&[])
            .unwrap()
            .pptr(ptr(0, 0));
        let mut filter = ObjectWriter::new(false);
        filter.pptr(ptr(0, base)).pptr(ptr(1, *id));
        objects.extend([
            object(&TYPES, base, ClassId::GAME_OBJECT, owner.finish()),
            object(&TYPES, base + 1, ClassId::TRANSFORM, transform.finish()),
            object(&TYPES, base + 2, ClassId::MESH_FILTER, filter.finish()),
        ]);
    }
    write_file(dir, "level0", &TYPES, None, objects, &[external]);
    plan_player_scene(dir, "level0", &ScriptLayouts::new(Vec::new())).unwrap()
}

fn filter_meshes(plan: &ScenePlan) -> Vec<Json> {
    plan.objects
        .iter()
        .map(|object| {
            let [filter] = object.components.as_slice() else {
                panic!("expected one filter: {:?}", object.components);
            };
            let filter = serde_json::to_value(filter).unwrap();
            assert_eq!(filter["type"], "MeshFilter");
            filter.get("mesh").expect("explicit mesh field").clone()
        })
        .collect()
}

#[test]
fn scene_filters_share_one_asset_per_built_in_shape() {
    let plan = plan(
        "Library/unity default resources",
        &[10210, 10202, 10210, 10207, 10209],
    );
    let shape = |name: &str| json!({"type": "PrimitiveMesh", "shape": name});
    assert_eq!(
        serde_json::to_value(&plan.assets).unwrap(),
        json!([
            shape("Quad"),
            shape("Cube"),
            shape("Sphere"),
            shape("Plane")
        ])
    );
    assert_eq!(
        filter_meshes(&plan),
        [json!(0), json!(1), json!(0), json!(2), json!(3)]
    );
    assert_eq!(plan.differences, Vec::<String>::new());
    assert!(matches!(
        plan.assets.first(),
        Some(PlanAsset::PrimitiveMesh {
            shape: PrimitiveShape::Quad
        })
    ));
}

#[test]
fn a_scene_reference_that_is_not_a_built_in_shape_stays_null_and_is_listed() {
    for (external, id) in [
        ("Library/unity default resources", 10299),
        ("other.assets", 10210),
    ] {
        let plan = plan(external, &[id]);
        assert!(plan.assets.is_empty(), "{:?}", plan.assets);
        assert_eq!(filter_meshes(&plan), [Json::Null]);
        assert_eq!(
            plan.differences,
            [format!(
                "Prop: MeshFilter mesh references object {id} of file 1, which the plan does not hold"
            )]
        );
    }

    // A known mesh in another file must be refused by class, before decoding its payload.
    let dir = tempfile::tempdir().unwrap();
    let types = [ClassId::MESH];
    write_file(
        dir.path(),
        "other.assets",
        &types,
        None,
        vec![object(&types, 10210, ClassId::MESH, vec![0; 4])],
        &[],
    );
    let plan = plan_in(dir.path(), "other.assets", &[10210]);
    assert!(plan.assets.is_empty(), "{:?}", plan.assets);
    assert_eq!(filter_meshes(&plan), [Json::Null]);
    assert_eq!(
        plan.differences,
        [
            "Prop: MeshFilter mesh references Mesh object 10210 of file 1, which scene plans do not hold"
        ]
    );
}
