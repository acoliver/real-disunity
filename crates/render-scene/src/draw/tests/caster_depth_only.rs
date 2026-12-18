//! Which fragment stage the shadow casters of a card level's draws record with: a level that
//! keeps every fragment of its cards casts through a program with no fragment stage, and a level
//! whose coverage drops fragments keeps the coverage test.

use super::lod_material::transition_scene;
use super::*;
use std::collections::BTreeSet;

const COVERAGE_TEST: &str = "fs_depth_opaque";

/// The fragment entry points the casters of `source` draw with from the camera's frame, in a
/// cascade that covers every placement.
fn caster_entries(source: &RenderScene) -> BTreeSet<Option<String>> {
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = context();
    let pipelines = ScenePipelines::new(
        context.device(),
        ScenePipelineOptions::new(SCENE_FORMAT, 1),
    )
    .unwrap();
    let mut gpu =
        upload_scene(context.device(), context.submission(), source, &pipelines).unwrap();
    gpu.set_frame(context.submission(), frame_from(pose()));
    gpu.flush_instances(context.device(), context.submission())
        .unwrap();
    let settings = crate::shadows::DirectionalShadowSettings {
        focus_meters: glam::Vec3::ZERO,
        half_extent_meters: 4.0,
        depth_half_extent_meters: 4.0,
        resolution: 64,
        depth_bias: 0.0,
        normal_bias_meters: 0.0,
        refresh_policy: crate::shadows::CascadeRefreshPolicy::default(),
    };
    let live = crate::shadows::object_casters(
        &pipelines,
        settings,
        worldrunner_render_plan::SceneShadowSampling::default(),
    );
    let matrix = glam::camera::rh::proj::directx::orthographic(-50.0, 50.0, -50.0, 50.0, 0.1, 200.0)
        * glam::camera::rh::view::look_at_mat4(
            glam::Vec3::new(0.0, 0.0, 100.0),
            glam::Vec3::ZERO,
            glam::Vec3::Y,
        );
    gpu.caster_fragment_entries(&live, crate::draw::ShadowCascade { index: 0, matrix })
}

fn entries(values: &[Option<&str>]) -> BTreeSet<Option<String>> {
    values
        .iter()
        .map(|value| value.map(str::to_owned))
        .collect()
}

/// A level whose card covers every fragment casts with no fragment stage. The complement of the
/// preceding level that a transition draws is the inverse of the card mask, which drops every
/// fragment of a fully covering card, so it keeps the coverage test.
#[test]
fn a_fully_covering_card_level_casts_without_a_fragment_stage() {
    assert_eq!(
        caster_entries(&transition_scene(1_000_000)),
        entries(&[None, Some(COVERAGE_TEST)])
    );
}

/// A card that covers part of its fragments drops the rest in the caster as in the forward pass,
/// in the level and in the complement of the level before it.
#[test]
fn a_partially_covering_card_level_keeps_the_coverage_test() {
    assert_eq!(
        caster_entries(&transition_scene(500_000)),
        entries(&[Some(COVERAGE_TEST)])
    );
}
