//! Early pipeline preparation in every depth route, and when the context, the programs or the route
//! change.
use super::declared_casters::declared_scene_without_declared_placements;
use super::selected_constants::{ConstantsSource, colours, draw_halves};
use super::selected_constants_routes::{ROUTES, Routed};
use super::selected_pipelines::{chosen, left, preparation, selection, source_renderer, stats};
use super::uniform_groups::{GREEN, RED, program, registrations};
use super::*;
use crate::draw::DeclaredFrame;
use crate::object::GameMaterialPrograms;
use std::sync::Arc;

fn first_choice() -> DeclaredFrame {
    selection(vec![chosen(811, 0, -0.45)])
}

fn both_choices() -> DeclaredFrame {
    selection(vec![chosen(811, 0, -0.45), chosen(812, 1, 0.45)])
}

#[test]
fn a_choice_first_selected_later_builds_no_pipeline_in_any_route() {
    let _session = crate::test_support::SceneTestSession::acquire();
    for (shared, split) in ROUTES {
        let source = ConstantsSource::new(first_choice());
        let mut routed = Routed::with_programs(source.clone(), shared, &registrations());
        routed.split(split);
        let case = format!("shared {shared}, split {split}");
        for _ in 0..2 {
            assert_eq!(routed.draw(&view()), left(RED), "{case}");
        }
        let built = stats(&routed.renderer).pipelines_built;
        source.set(both_choices());
        assert_eq!(routed.draw(&view()), colours(RED, GREEN), "{case}");
        assert_eq!(stats(&routed.renderer).pipelines_built, built, "{case}");
    }
}

#[test]
fn an_unchanged_frame_prepares_nothing_in_any_route() {
    let _session = crate::test_support::SceneTestSession::acquire();
    for (shared, split) in ROUTES {
        let source = ConstantsSource::new(both_choices());
        let mut routed = Routed::with_programs(source, shared, &registrations());
        routed.split(split);
        for _ in 0..2 {
            routed.draw(&view());
        }
        let before = preparation(stats(&routed.renderer));
        routed.draw(&view());
        assert_eq!(
            preparation(stats(&routed.renderer)),
            before,
            "shared {shared}, split {split}"
        );
    }
}

fn started(context: &GpuContext) -> (ShadowedScene, Arc<ConstantsSource>) {
    let source = ConstantsSource::new(first_choice());
    let mut renderer = source_renderer(
        context,
        &declared_scene_without_declared_placements(),
        &registrations(),
        source.clone(),
    );
    assert_eq!(draw_halves(&mut renderer, context), left(RED));
    (renderer, source)
}

#[test]
fn a_changed_target_format_prepares_every_choice_again_once() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = context();
    let (mut renderer, source) = started(&context);
    let before = stats(&renderer).pipelines_built;
    let format = wgpu::TextureFormat::Rgba8UnormSrgb;
    renderer.scene_mut().set_deferred_route(Some(
        DeferredRoute::new(vec![("albedo", format)]).with_group_source(source.clone()),
    ));
    assert_eq!(draw_halves(&mut renderer, &context), left(RED));
    let built = stats(&renderer).pipelines_built;
    assert_eq!(built - before, 6, "two choices in three states");
    source.set(both_choices());
    assert_eq!(draw_halves(&mut renderer, &context), colours(RED, GREEN));
    assert_eq!(stats(&renderer).pipelines_built, built);
}

#[test]
fn leaving_the_source_and_returning_prepares_and_installs_nothing() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = context();
    let (mut renderer, source) = started(&context);
    // The returning group may bind its block again, so sets are not compared.
    let pipelines = |renderer: &ShadowedScene| {
        let [built, keys, _] = preparation(stats(renderer));
        [built, keys]
    };
    let before = pipelines(&renderer);
    let installed = renderer.scene_mut().installed_programs_for_test();
    renderer.scene_mut().set_deferred_route(Some(route()));
    frame(&mut renderer, &context);
    renderer
        .scene_mut()
        .set_deferred_route(Some(route().with_group_source(source)));
    assert_eq!(draw_halves(&mut renderer, &context), left(RED));
    assert_eq!(pipelines(&renderer), before);
    assert_eq!(
        renderer.scene_mut().installed_programs_for_test(),
        installed
    );
}

#[test]
fn a_route_without_a_source_prepares_only_its_registered_groups() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = context();
    let scene = declared_scene_without_declared_placements();
    let mut renderer = shadowed(&context, &scene, settings()).unwrap();
    renderer.scene_mut().set_deferred_route(Some(route()));
    frame(&mut renderer, &context);
    let before = stats(&renderer).pipelines_built;
    let mut programs = registrations();
    programs.register_group(chosen(813, 0, -0.45)).unwrap();
    renderer
        .scene_mut()
        .set_game_material_programs(&programs)
        .unwrap();
    assert_eq!(draw_halves(&mut renderer, &context), left(RED));
    assert_eq!(stats(&renderer).pipelines_built - before, 1);
}

#[test]
fn a_choice_that_cannot_be_prepared_refuses_the_frame_by_name() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = context();
    // Choice 1 writes integers, which the target cannot hold, and no group selects it.
    let mut broken = program(1);
    broken.stages.fragment.source = StageSource::Wgsl(Arc::from(
        "@fragment fn fs_selected() -> @location(0) vec4<u32> { return vec4<u32>(1u); }",
    ));
    let mut programs = GameMaterialPrograms::default();
    programs.register(program(0));
    programs.register(broken);
    let source = ConstantsSource::new(first_choice());
    let mut renderer = source_renderer(
        &context,
        &declared_scene_without_declared_placements(),
        &programs,
        source,
    );
    let target = OffscreenTarget::new(context.device(), view().viewport()).unwrap();
    let mut scheduler = crate::compositor::FrameRenderer::new(context.device());
    let error = render_target(&mut renderer, &mut scheduler, &context, &view(), &target)
        .expect_err("choice 1 cannot be prepared")
        .to_string();
    for name in ["format 0", "choice 1"] {
        assert!(error.contains(name), "{name} is missing from: {error}");
    }

    renderer
        .scene_mut()
        .set_game_material_programs(&registrations())
        .unwrap();
    assert_eq!(draw_halves(&mut renderer, &context), left(RED));
}
