//! Animators of a player's prefabs and scenes, and the controller assets they reference: an
//! animator plans with its settings and the asset index of its controller, controllers and
//! override controllers plan with the clips they list, and what the plan cannot hold binds
//! null and is listed.

#[path = "support/player_file.rs"]
mod player_file;
use player_file::{object, ptr, write_file};

use serde_json::{Value as Json, json};
use worldrunner_unity_import::{
    plan::ScenePlan,
    player_plan::plan_player_scene,
    player_resources::{ResourceAsset, ResourcesPlan, plan_player_resources},
};
use worldrunner_unity_serialized::{
    ClassId,
    object::PPtr,
    script_data::ScriptLayouts,
    write::{ObjectData, ObjectWriter},
};

fn game_object(name: &str, components: &[PPtr]) -> Vec<u8> {
    let mut w = ObjectWriter::new(false);
    w.pptrs(components).unwrap().u32(0).string(name).unwrap();
    w.u16(0).u8(1);
    w.finish()
}

fn transform(game_object: i64) -> Vec<u8> {
    let mut w = ObjectWriter::new(false);
    w.pptr(ptr(0, game_object)).floats(&[0.0, 0.0, 0.0, 1.0]);
    w.floats(&[0.0; 3]).floats(&[1.0; 3]);
    w.pptrs(&[]).unwrap().pptr(ptr(0, 0));
    w.finish()
}

const TYPES: [ClassId; 7] = [
    ClassId::GAME_OBJECT,
    ClassId::TRANSFORM,
    ClassId::RESOURCE_MANAGER,
    ClassId::ANIMATOR,
    ClassId::ANIMATOR_CONTROLLER,
    ClassId::ANIMATOR_OVERRIDE_CONTROLLER,
    ClassId::ANIMATION_CLIP,
];

/// What an animator of a test sets: the references and the two modes and flag bytes.
struct AnimatorSpec {
    object: i64,
    enabled: bool,
    avatar: PPtr,
    controller: PPtr,
    modes: [i32; 2],
    flags: [u8; 8],
}

fn animator(spec: &AnimatorSpec) -> Vec<u8> {
    let mut w = ObjectWriter::new(false);
    w.pptr(ptr(0, spec.object))
        .u8(u8::from(spec.enabled))
        .align();
    w.pptr(spec.avatar).pptr(spec.controller);
    w.i32(spec.modes[0]).i32(spec.modes[1]);
    w.bytes(&spec.flags);
    w.finish()
}

fn plain(object: i64, controller: PPtr) -> AnimatorSpec {
    AnimatorSpec {
        object,
        enabled: true,
        avatar: ptr(0, 0),
        controller,
        modes: [0, 0],
        flags: [0; 8],
    }
}

/// A controller with four parameters and no layers that lists `clips`.
fn controller(name: &str, clips: &[PPtr]) -> Vec<u8> {
    let mut w = ObjectWriter::new(false);
    w.string(name).unwrap().align();
    w.u32(0).i32(0).i32(0);
    let entries = [
        (-1_913_438_663, "Stride", 3, 0),
        (-700_683_835, "Alert", 4, 1),
        (-799_744_998, "Pace", 1, 0),
        (-201_737_511, "Blink", 9, 0),
    ];
    w.i32(4);
    for (hash, _, kind, index) in entries {
        w.i32(hash).i32(kind).u32(index);
    }
    w.i32(0).i32(0).i32(0);
    w.i32(1).f32(0.625).i32(1).i32(-7);
    w.i32(2).bytes(&[0, 1]).align().i32(0);
    w.i32(4);
    for (hash, name, _, _) in entries {
        w.i32(hash).string(name).unwrap().align();
    }
    w.pptrs(clips).unwrap();
    w.i32(0).i32(0).i32(0);
    w.u8(0).align();
    w.finish()
}

fn override_controller(name: &str, base: PPtr, pairs: &[(PPtr, PPtr)]) -> Vec<u8> {
    let mut w = ObjectWriter::new(false);
    w.string(name).unwrap().align().pptr(base);
    w.i32(i32::try_from(pairs.len()).unwrap());
    for &(original, replacement) in pairs {
        w.pptr(original).pptr(replacement);
    }
    w.finish()
}

fn clip(name: &str) -> Vec<u8> {
    let mut w = ObjectWriter::new(false);
    w.string(name).unwrap().align().bytes(&[7; 12]);
    w.finish()
}

fn resource_manager(prefabs: &[(&str, i64)]) -> Vec<u8> {
    let mut w = ObjectWriter::new(false);
    w.i32(i32::try_from(prefabs.len()).unwrap());
    for &(path, target) in prefabs {
        w.string(path).unwrap().pptr(ptr(1, target));
    }
    w.i32(0);
    w.finish()
}

/// A prefab object of `name` with a transform and one animator at the next path IDs.
fn prefab(object_id: i64, name: &str, spec: &AnimatorSpec) -> Vec<ObjectData> {
    vec![
        object(
            &TYPES,
            object_id,
            ClassId::GAME_OBJECT,
            game_object(name, &[ptr(0, object_id + 1), ptr(0, object_id + 2)]),
        ),
        object(
            &TYPES,
            object_id + 1,
            ClassId::TRANSFORM,
            transform(object_id),
        ),
        object(&TYPES, object_id + 2, ClassId::ANIMATOR, animator(spec)),
    ]
}

/// A "Unit" prefab with an animator on an override controller (path 20) of a base controller
/// (21) that lists clips 30 and 32; the override replaces clip 30 with 31 and keeps clip 32.
/// A "Static" prefab has an animator with no controller. A "Lost" prefab's animator names an
/// avatar and a controller the file does not hold.
fn plan() -> (tempfile::TempDir, ResourcesPlan) {
    let dir = tempfile::tempdir().unwrap();
    write_file(
        dir.path(),
        "globalgamemanagers",
        &TYPES,
        None,
        vec![object(
            &TYPES,
            1,
            ClassId::RESOURCE_MANAGER,
            resource_manager(&[("unit", 2), ("static", 5), ("lost", 8)]),
        )],
        &["resources.assets"],
    );
    let unit = AnimatorSpec {
        enabled: false,
        modes: [2, 1],
        flags: [1, 0, 1, 0, 1, 1, 1, 1],
        ..plain(2, ptr(0, 20))
    };
    let lost = AnimatorSpec {
        avatar: ptr(0, 700),
        ..plain(8, ptr(0, 701))
    };
    let mut objects = prefab(2, "Unit", &unit);
    objects.extend(prefab(5, "Static", &plain(5, ptr(0, 0))));
    objects.extend(prefab(8, "Lost", &lost));
    objects.push(object(
        &TYPES,
        20,
        ClassId::ANIMATOR_OVERRIDE_CONTROLLER,
        override_controller(
            "Nets Animator",
            ptr(0, 21),
            &[(ptr(0, 30), ptr(0, 31)), (ptr(0, 32), ptr(0, 0))],
        ),
    ));
    objects.push(object(
        &TYPES,
        21,
        ClassId::ANIMATOR_CONTROLLER,
        controller("Base", &[ptr(0, 30), ptr(0, 32)]),
    ));
    for (id, name) in [(30, "Walk"), (31, "WalkNets"), (32, "Idle")] {
        objects.push(object(&TYPES, id, ClassId::ANIMATION_CLIP, clip(name)));
    }
    write_file(dir.path(), "resources.assets", &TYPES, None, objects, &[]);
    let plan = plan_player_resources(
        dir.path(),
        &ScriptLayouts::new(Vec::new()),
        &dir.path().join("out"),
    )
    .unwrap();
    (dir, plan)
}

fn as_json(plan: &ResourcesPlan, index: usize) -> Json {
    serde_json::to_value(&plan.assets[index]).unwrap()
}

/// The index and plan entry of the asset of `kind` named `name`; there is exactly one.
fn named(plan: &ResourcesPlan, kind: &str, name: &str) -> (usize, Json) {
    let found: Vec<_> = (0..plan.assets.len())
        .map(|i| (i, as_json(plan, i)))
        .filter(|(_, asset)| asset["type"] == kind && asset["name"] == name)
        .collect();
    assert_eq!(found.len(), 1, "{kind} {name}: {:?}", plan.assets);
    found.into_iter().next().unwrap()
}

fn prefab_components(dir: &tempfile::TempDir, plan: &ResourcesPlan, name: &str) -> Vec<Json> {
    let file = plan
        .assets
        .iter()
        .find_map(|asset| match asset {
            ResourceAsset::Prefab { name: n, plan } if n == name => Some(plan),
            _ => None,
        })
        .unwrap_or_else(|| panic!("prefab {name}: {:?}", plan.assets));
    let bytes = std::fs::read(dir.path().join("out").join(file)).unwrap();
    let scene: Json = serde_json::from_slice(&bytes).unwrap();
    scene["objects"][0]["components"]
        .as_array()
        .unwrap()
        .clone()
}

#[test]
fn an_animator_plans_its_settings_and_the_asset_index_of_its_controller() {
    let (dir, plan) = plan();
    let (controller, _) = named(&plan, "AnimatorOverrideController", "Nets Animator");
    assert_eq!(
        prefab_components(&dir, &plan, "Unit"),
        vec![json!({
            "type": "Animator", "enabled": false, "controller": controller,
            "culling_mode": 2, "update_mode": 1, "apply_root_motion": true,
            "linear_velocity_blending": false, "stabilize_feet": true,
            "keep_state_on_disable": true, "write_defaults_on_disable": true,
        })]
    );
}

#[test]
fn an_override_controller_plans_its_base_and_the_clips_it_replaces() {
    let (_dir, plan) = plan();
    let (base, base_json) = named(&plan, "AnimatorController", "Base");
    let (walk, _) = named(&plan, "AnimationClip", "Walk");
    let (walk_nets, _) = named(&plan, "AnimationClip", "WalkNets");
    let (idle, _) = named(&plan, "AnimationClip", "Idle");
    let (_, nets) = named(&plan, "AnimatorOverrideController", "Nets Animator");
    assert_eq!(
        nets,
        json!({
            "type": "AnimatorOverrideController", "name": "Nets Animator", "base_controller": base,
            "overrides": [
                {"original": walk, "replacement": walk_nets},
                {"original": idle, "replacement": null},
            ],
        })
    );
    assert_eq!(
        base_json,
        json!({"type": "AnimatorController", "name": "Base", "clips": [walk, idle], "parameters": expected_parameters()})
    );
}

fn expected_parameters() -> Json {
    json!([
        {"name": "Stride", "name_hash": -1_913_438_663, "type": "Int", "default": -7},
        {"name": "Alert", "name_hash": -700_683_835, "type": "Bool", "default": true},
        {"name": "Pace", "name_hash": -799_744_998, "type": "Float", "default": 0.625},
        {"name": "Blink", "name_hash": -201_737_511, "type": "Trigger", "default": false},
    ])
}

#[test]
fn a_controller_plans_its_parameters_in_serialized_order() {
    let (_dir, plan) = plan();
    let (_, base) = named(&plan, "AnimatorController", "Base");
    assert_eq!(base["parameters"], expected_parameters());
}

#[test]
fn a_clip_plans_once_however_many_controllers_list_it() {
    let (_dir, plan) = plan();
    let clips = (0..plan.assets.len())
        .filter(|&i| as_json(&plan, i)["type"] == "AnimationClip")
        .count();
    assert_eq!(clips, 3);
}

#[test]
fn an_animator_with_no_controller_plans_null_and_lists_nothing() {
    let (dir, plan) = plan();
    let components = prefab_components(&dir, &plan, "Static");
    assert_eq!(components[0]["controller"], Json::Null);
    assert_eq!(components[0]["enabled"], true);
    assert!(
        plan.differences.iter().all(|d| !d.contains("Static")),
        "{:?}",
        plan.differences
    );
}

#[test]
fn a_controller_the_plan_cannot_hold_is_listed_and_binds_null_and_an_avatar_adds_no_line() {
    let (dir, plan) = plan();
    let components = prefab_components(&dir, &plan, "Lost");
    assert_eq!(components[0]["controller"], Json::Null);
    let lost: Vec<_> = plan
        .differences
        .iter()
        .filter(|d| d.starts_with("prefab Lost:"))
        .cloned()
        .collect();
    assert_eq!(
        lost,
        vec![
            "prefab Lost: Lost: Animator controller references object 701 of file 0, which the plan does not hold",
        ]
    );
}

/// Plans a single scene file holding `objects` and returns its plan.
fn scene_plan(objects: Vec<ObjectData>) -> (tempfile::TempDir, ScenePlan) {
    let dir = tempfile::tempdir().unwrap();
    write_file(dir.path(), "level0", &TYPES, None, objects, &[]);
    let plan = plan_player_scene(dir.path(), "level0", &ScriptLayouts::new(Vec::new())).unwrap();
    (dir, plan)
}

fn scene_component(plan: &ScenePlan, object: usize) -> Json {
    serde_json::to_value(&plan.objects[object].components[0]).unwrap()
}

fn scene_as_json(plan: &ScenePlan, index: usize) -> Json {
    serde_json::to_value(&plan.assets[index]).unwrap()
}

/// The index and plan entry of the scene asset of `kind` named `name`; there is exactly one.
fn scene_named(plan: &ScenePlan, kind: &str, name: &str) -> (usize, Json) {
    let found: Vec<_> = (0..plan.assets.len())
        .map(|i| (i, scene_as_json(plan, i)))
        .filter(|(_, asset)| asset["type"] == kind && asset["name"] == name)
        .collect();
    assert_eq!(found.len(), 1, "{kind} {name}: {:?}", plan.assets);
    found.into_iter().next().unwrap()
}

/// A scene whose two animators share one override controller (path 20) of a base controller
/// (21) listing clips 30 and 32; the override replaces clip 30 with 31 and keeps clip 32.
fn shared_scene() -> Vec<ObjectData> {
    let mut objects = prefab(2, "Hero", &plain(2, ptr(0, 20)));
    objects.extend(prefab(5, "Twin", &plain(5, ptr(0, 20))));
    objects.push(object(
        &TYPES,
        20,
        ClassId::ANIMATOR_OVERRIDE_CONTROLLER,
        override_controller(
            "Nets Animator",
            ptr(0, 21),
            &[(ptr(0, 30), ptr(0, 31)), (ptr(0, 32), ptr(0, 0))],
        ),
    ));
    objects.push(object(
        &TYPES,
        21,
        ClassId::ANIMATOR_CONTROLLER,
        controller("Base", &[ptr(0, 30), ptr(0, 32)]),
    ));
    for (id, name) in [(30, "Walk"), (31, "WalkNets"), (32, "Idle")] {
        objects.push(object(&TYPES, id, ClassId::ANIMATION_CLIP, clip(name)));
    }
    objects
}

#[test]
fn a_scene_with_two_animators_shares_one_override_base_parameters_and_clips_dependency_first() {
    let (_dir, plan) = scene_plan(shared_scene());
    let (nets, nets_json) = scene_named(&plan, "AnimatorOverrideController", "Nets Animator");
    let (base, base_json) = scene_named(&plan, "AnimatorController", "Base");
    let (walk, walk_json) = scene_named(&plan, "AnimationClip", "Walk");
    let (walk_nets, _) = scene_named(&plan, "AnimationClip", "WalkNets");
    let (idle, _) = scene_named(&plan, "AnimationClip", "Idle");
    assert_eq!(
        plan.assets.len(),
        5,
        "one override, one base and three clips"
    );
    assert_eq!(scene_component(&plan, 0)["controller"], Json::from(nets));
    assert_eq!(scene_component(&plan, 1)["controller"], Json::from(nets));
    assert!(
        walk < base && idle < base && walk < nets && walk_nets < nets && base < nets,
        "dependencies plan before their dependents: walk {walk}, walk_nets {walk_nets}, idle {idle}, base {base}, nets {nets}"
    );
    assert_eq!(walk_json, json!({"type": "AnimationClip", "name": "Walk"}));
    assert_eq!(
        base_json,
        json!({"type": "AnimatorController", "name": "Base", "clips": [walk, idle], "parameters": expected_parameters()})
    );
    assert_eq!(
        nets_json,
        json!({
            "type": "AnimatorOverrideController", "name": "Nets Animator", "base_controller": base,
            "overrides": [
                {"original": walk, "replacement": walk_nets},
                {"original": idle, "replacement": null},
            ],
        })
    );
    assert!(plan.differences.is_empty(), "{:?}", plan.differences);
}

#[test]
fn a_scene_animator_with_no_controller_plans_null_and_lists_nothing() {
    let (_dir, plan) = scene_plan(prefab(2, "Static", &plain(2, ptr(0, 0))));
    let component = scene_component(&plan, 0);
    assert_eq!(component["type"], "Animator");
    assert_eq!(component["controller"], Json::Null);
    assert!(plan.assets.is_empty());
    assert!(plan.differences.is_empty());
}

#[test]
fn a_scene_animator_with_a_missing_controller_binds_null_and_is_named() {
    let (_dir, plan) = scene_plan(prefab(2, "Hero", &plain(2, ptr(0, 701))));
    assert_eq!(scene_component(&plan, 0)["controller"], Json::Null);
    assert_eq!(
        plan.differences,
        vec![
            "Hero: Animator controller references object 701 of file 0, which the plan does not hold"
        ]
    );
}

#[test]
fn a_scene_controller_with_a_missing_clip_keeps_the_controller_and_names_the_clip() {
    let mut objects = prefab(2, "Hero", &plain(2, ptr(0, 20)));
    objects.push(object(
        &TYPES,
        20,
        ClassId::ANIMATOR_CONTROLLER,
        controller("Base", &[ptr(0, 30), ptr(0, 999)]),
    ));
    objects.push(object(&TYPES, 30, ClassId::ANIMATION_CLIP, clip("Walk")));
    let (_dir, plan) = scene_plan(objects);
    let (base, base_json) = scene_named(&plan, "AnimatorController", "Base");
    let (walk, _) = scene_named(&plan, "AnimationClip", "Walk");
    assert_eq!(scene_component(&plan, 0)["controller"], Json::from(base));
    assert_eq!(base_json["clips"], json!([walk, Json::Null]));
    assert_eq!(
        plan.differences,
        vec![
            "animator controller Base: clip references object 999 of file 0, which the plan does not hold"
        ]
    );
}

#[test]
fn a_scene_override_with_missing_base_and_replacement_keeps_its_pairs_and_names_them() {
    let mut objects = prefab(2, "Hero", &plain(2, ptr(0, 20)));
    objects.push(object(
        &TYPES,
        20,
        ClassId::ANIMATOR_OVERRIDE_CONTROLLER,
        override_controller(
            "Nets Animator",
            ptr(0, 901),
            &[(ptr(0, 30), ptr(0, 902)), (ptr(0, 32), ptr(0, 0))],
        ),
    ));
    objects.push(object(&TYPES, 30, ClassId::ANIMATION_CLIP, clip("Walk")));
    objects.push(object(&TYPES, 32, ClassId::ANIMATION_CLIP, clip("Idle")));
    let (_dir, plan) = scene_plan(objects);
    let (_, nets) = scene_named(&plan, "AnimatorOverrideController", "Nets Animator");
    let (walk, _) = scene_named(&plan, "AnimationClip", "Walk");
    let (idle, _) = scene_named(&plan, "AnimationClip", "Idle");
    assert_eq!(
        nets,
        json!({
            "type": "AnimatorOverrideController", "name": "Nets Animator", "base_controller": Json::Null,
            "overrides": [
                {"original": walk, "replacement": Json::Null},
                {"original": idle, "replacement": Json::Null},
            ],
        })
    );
    assert_eq!(
        plan.differences,
        vec![
            "animator override controller Nets Animator: base controller references object 901 of file 0, which the plan does not hold",
            "animator override controller Nets Animator: replacement clip references object 902 of file 0, which the plan does not hold",
        ]
    );
}

#[test]
fn a_scene_override_naming_itself_as_base_binds_null_and_is_named_without_looping() {
    let mut objects = prefab(2, "Hero", &plain(2, ptr(0, 20)));
    objects.push(object(
        &TYPES,
        20,
        ClassId::ANIMATOR_OVERRIDE_CONTROLLER,
        override_controller("Loop", ptr(0, 20), &[(ptr(0, 30), ptr(0, 0))]),
    ));
    objects.push(object(&TYPES, 30, ClassId::ANIMATION_CLIP, clip("Walk")));
    let (_dir, plan) = scene_plan(objects);
    let (loop_asset, loop_json) = scene_named(&plan, "AnimatorOverrideController", "Loop");
    let (walk, _) = scene_named(&plan, "AnimationClip", "Walk");
    assert_eq!(
        scene_component(&plan, 0)["controller"],
        Json::from(loop_asset)
    );
    assert_eq!(
        loop_json,
        json!({
            "type": "AnimatorOverrideController", "name": "Loop", "base_controller": Json::Null,
            "overrides": [{"original": walk, "replacement": Json::Null}],
        })
    );
    assert_eq!(
        plan.differences,
        vec![
            "animator override controller Loop: base controller references AnimatorOverrideController object 20 of file 0, which is already being planned"
        ]
    );
}

#[test]
fn a_scene_controller_listing_an_override_controller_binds_null_and_is_named() {
    let mut objects = prefab(2, "Hero", &plain(2, ptr(0, 20)));
    objects.push(object(
        &TYPES,
        20,
        ClassId::ANIMATOR_CONTROLLER,
        controller("Base", &[ptr(0, 30), ptr(0, 21)]),
    ));
    objects.push(object(
        &TYPES,
        21,
        ClassId::ANIMATOR_OVERRIDE_CONTROLLER,
        override_controller("Nets Animator", ptr(0, 20), &[(ptr(0, 30), ptr(0, 0))]),
    ));
    objects.push(object(&TYPES, 30, ClassId::ANIMATION_CLIP, clip("Walk")));
    let (_dir, plan) = scene_plan(objects);
    let (base, base_json) = scene_named(&plan, "AnimatorController", "Base");
    let (walk, _) = scene_named(&plan, "AnimationClip", "Walk");
    assert_eq!(scene_component(&plan, 0)["controller"], Json::from(base));
    assert_eq!(base_json["clips"], json!([walk, Json::Null]));
    assert_eq!(
        plan.differences,
        vec![
            "animator controller Base: clip references AnimatorOverrideController object 21 of file 0, which is not an AnimationClip",
        ]
    );
}

#[test]
fn a_scene_override_with_a_wrong_typed_base_and_original_binds_null_and_names_them() {
    let mut objects = prefab(2, "Hero", &plain(2, ptr(0, 20)));
    objects.push(object(
        &TYPES,
        20,
        ClassId::ANIMATOR_OVERRIDE_CONTROLLER,
        override_controller(
            "Nets Animator",
            ptr(0, 30),
            &[(ptr(0, 21), ptr(0, 32)), (ptr(0, 32), ptr(0, 0))],
        ),
    ));
    objects.push(object(
        &TYPES,
        21,
        ClassId::ANIMATOR_CONTROLLER,
        controller("Base", &[ptr(0, 32)]),
    ));
    objects.push(object(&TYPES, 30, ClassId::ANIMATION_CLIP, clip("Walk")));
    objects.push(object(&TYPES, 32, ClassId::ANIMATION_CLIP, clip("Idle")));
    let (_dir, plan) = scene_plan(objects);
    let (_, nets) = scene_named(&plan, "AnimatorOverrideController", "Nets Animator");
    let (idle, _) = scene_named(&plan, "AnimationClip", "Idle");
    assert_eq!(
        nets,
        json!({
            "type": "AnimatorOverrideController", "name": "Nets Animator", "base_controller": Json::Null,
            "overrides": [
                {"original": Json::Null, "replacement": idle},
                {"original": idle, "replacement": Json::Null},
            ],
        })
    );
    assert_eq!(
        plan.differences,
        vec![
            "animator override controller Nets Animator: base controller references AnimationClip object 30 of file 0, which is not an AnimatorController",
            "animator override controller Nets Animator: original clip references AnimatorController object 21 of file 0, which is not an AnimationClip",
        ]
    );
}

#[test]
fn a_scene_of_mutually_based_overrides_plans_both_with_the_cycle_named() {
    let mut objects = prefab(2, "Hero", &plain(2, ptr(0, 20)));
    objects.push(object(
        &TYPES,
        20,
        ClassId::ANIMATOR_OVERRIDE_CONTROLLER,
        override_controller("First", ptr(0, 21), &[(ptr(0, 30), ptr(0, 0))]),
    ));
    objects.push(object(
        &TYPES,
        21,
        ClassId::ANIMATOR_OVERRIDE_CONTROLLER,
        override_controller("Second", ptr(0, 20), &[(ptr(0, 30), ptr(0, 0))]),
    ));
    objects.push(object(&TYPES, 30, ClassId::ANIMATION_CLIP, clip("Walk")));
    let (_dir, plan) = scene_plan(objects);
    let (first, first_json) = scene_named(&plan, "AnimatorOverrideController", "First");
    let (second, second_json) = scene_named(&plan, "AnimatorOverrideController", "Second");
    let (walk, _) = scene_named(&plan, "AnimationClip", "Walk");
    assert_eq!(scene_component(&plan, 0)["controller"], Json::from(first));
    assert_eq!(first_json["base_controller"], Json::from(second));
    assert_eq!(second_json["base_controller"], Json::Null);
    assert_eq!(
        first_json["overrides"],
        json!([{"original": walk, "replacement": Json::Null}])
    );
    assert_eq!(
        second_json["overrides"],
        json!([{"original": walk, "replacement": Json::Null}])
    );
    assert!(
        walk < second && second < first,
        "the clip plans before Second and Second before First"
    );
    assert_eq!(
        plan.differences,
        vec![
            "animator override controller Second: base controller references AnimatorOverrideController object 20 of file 0, which is already being planned"
        ]
    );
}
