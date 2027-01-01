use super::*;
use crate::compositor::ColorDepth;
use crate::shadows::sdsm::{AdoptionPolicy, HostFrame, SdsmSettings};
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};
use worldrunner_render_post::{AttachmentView, GameFeatureId, GamePassId, ResourceRef};

pub(super) fn fitted_settings() -> SdsmSettings {
    SdsmSettings {
        policy: AdoptionPolicy::Interactive {
            latency_frames: 1,
            contraction_frames: 0,
        },
        range: super::super::sdsm::policy(),
    }
}

pub(super) fn fitted_draw(
    frame: &mut super::normals::SharedFrame,
    context: &GpuContext,
    capture: bool,
) -> Result<(), ShadowError> {
    let targets = frame.frame.targets();
    let color = targets.scene().texture().clone();
    let depth = targets.depth().texture().clone();
    fitted_draw_into(frame, context, capture, [&color, &depth])
}

fn fitted_draw_into(
    frame: &mut super::normals::SharedFrame,
    context: &GpuContext,
    capture: bool,
    [color, depth]: [&wgpu::Texture; 2],
) -> Result<(), ShadowError> {
    let _ = crate::compositor::plan_trace::take();
    crate::scene_metadata::EXECUTED_PASSES.with_borrow_mut(std::mem::take);
    let color = AttachmentView::new(ResourceRef::new("scene color"), color)?;
    let depth = AttachmentView::new(ResourceRef::new("scene depth"), depth)?;
    frame
        .scene
        .render_depth_fitted_host(
            context,
            &frame.view,
            ColorDepth {
                color: &color,
                depth: &depth,
            },
            HostFrame {
                source_frame: None,
                same_frame_capture: capture,
                terms: &[],
            },
            &mut frame.frame,
        )
        .map(|_| ())
}

/// A texture like `source` at half its extent.
fn half_size(context: &GpuContext, source: &wgpu::Texture) -> wgpu::Texture {
    context.device().create_texture(&wgpu::TextureDescriptor {
        label: Some("half-size scene target"),
        size: wgpu::Extent3d {
            width: source.width() / 2,
            height: source.height() / 2,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: source.format(),
        usage: source.usage(),
        view_formats: &[],
    })
}

fn split_plans() -> (Vec<String>, Vec<String>) {
    let plans = crate::compositor::plan_trace::take();
    let prefixes: Vec<_> = plans.iter().filter(|plan| plan.prefix).collect();
    let fulls: Vec<_> = plans.iter().filter(|plan| !plan.prefix).collect();
    assert_eq!(
        (prefixes.len(), fulls.len()),
        (1, 1),
        "expected one prefix and one full plan, got {plans:?}"
    );
    let prefix = prefixes[0];
    let full = fulls[0];
    let relevant = |passes: &[String]| {
        passes
            .iter()
            .filter(|pass| {
                pass.starts_with("DeferredGbuffer#0 ")
                    || pass.starts_with("Game(normals/prepass-depth)#0 ")
                    || pass.starts_with("Game(normals/post-gbuffer-normals)#0 ")
            })
            .cloned()
            .collect::<Vec<_>>()
    };
    (relevant(&prefix.passes), relevant(&full.passes))
}

fn plan_entry<'a>(entries: &'a [String], start: &str) -> &'a String {
    entries
        .iter()
        .find(|pass| pass.starts_with(start))
        .expect("plan entry")
}

fn assert_draws() {
    let executed = crate::scene_metadata::EXECUTED_PASSES.with_borrow_mut(std::mem::take);
    let order = [
        PassSlot::DepthNormalPrepass,
        PassSlot::Game(GamePassId {
            feature: GameFeatureId::new("normals"),
            pass: "prepass-depth",
            index: 0,
        }),
        PassSlot::DeferredGbuffer,
        PassSlot::Game(GamePassId {
            feature: GameFeatureId::new("normals"),
            pass: "post-gbuffer-normals",
            index: 0,
        }),
        PassSlot::DepthPyramid(0),
    ];
    let drawn: Vec<_> = executed
        .into_iter()
        .filter(|slot| order.contains(slot))
        .collect();
    assert_eq!(
        drawn, order,
        "split must draw each slot once, in this order"
    );
    let (prefix, full) = split_plans();
    assert_eq!(
        prefix.len(),
        3,
        "prefix must list G-buffer and both game entries"
    );
    assert_eq!(
        full.len(),
        3,
        "full plan must list G-buffer and both game entries"
    );
    assert_eq!(
        plan_entry(&prefix, "DeferredGbuffer#0 "),
        plan_entry(&full, "DeferredGbuffer#0 "),
        "prefix and full G-buffer declarations and loads must match"
    );
    for pass in [
        "Game(normals/prepass-depth)#0 ",
        "Game(normals/post-gbuffer-normals)#0 ",
    ] {
        assert_eq!(
            plan_entry(&prefix, pass),
            plan_entry(&full, pass),
            "prefix and full game declarations and loads must match"
        );
    }
}

pub(super) fn assert_products(
    frame: &mut super::normals::SharedFrame,
    context: &GpuContext,
    writer: bool,
) {
    let albedo = super::normals::albedo(context, frame);
    let depth_texture = &frame
        .frame
        .ssao
        .as_ref()
        .expect("fitted prepass metadata")
        .depth;
    let depth =
        super::combined::read_aspect(context, depth_texture, wgpu::TextureAspect::DepthOnly, 4);
    let normal = super::normals::normals(context, &frame.frame);
    let lit = super::super::shadowed_capture::captured(context, &frame.frame).colour;
    let mut covered = 0;
    let mut lit_pixels = 0;
    for (index, pixel) in albedo.iter().enumerate() {
        if *pixel == super::super::deferred_gbuffer::ALBEDO {
            covered += 1;
            let start = index * 4;
            let value =
                f32::from_le_bytes(depth[start..start + 4].try_into().expect("depth texel"));
            assert!(
                value < 1.0,
                "visible fitted albedo must have frame depth at {index}"
            );
            if writer {
                assert_eq!(
                    &normal[index * 8..index * 8 + 8],
                    &[0, 0, 0, 0, 0, 60, 0, 60],
                    "fitted normals must contain the writer's +Z at {index}"
                );
            }
            lit_pixels += usize::from(
                lit[index * 8..index * 8 + 8]
                    .iter()
                    .any(|channel| *channel != 0),
            );
        }
    }
    assert!(
        covered > 0,
        "fitted G-buffer albedo region must be nonempty"
    );
    assert!(
        lit_pixels > 0,
        "fitted route must produce nonzero lit colour"
    );
}

fn assert_no_writer_draws() {
    let executed = crate::scene_metadata::EXECUTED_PASSES.with_borrow_mut(std::mem::take);
    for slot in [
        PassSlot::DepthNormalPrepass,
        PassSlot::DeferredGbuffer,
        PassSlot::DepthPyramid(0),
    ] {
        assert_eq!(
            executed.iter().filter(|&&seen| seen == slot).count(),
            1,
            "writer-free split must draw each stock slot once: {slot:?}"
        );
    }
    assert!(
        !executed
            .iter()
            .any(|slot| matches!(slot, PassSlot::Game(_))),
        "writer-free split must not execute a game writer"
    );
    let (prefix, full) = split_plans();
    assert_eq!(
        prefix.len(),
        1,
        "writer-free prefix must list its G-buffer once"
    );
    assert_eq!(
        full.len(),
        1,
        "writer-free full plan must list its G-buffer once"
    );
    assert_eq!(
        prefix[0], full[0],
        "writer-free G-buffer declarations and loads must match"
    );
}

fn assert_whole_frame(frame: &mut super::normals::SharedFrame, context: &GpuContext) {
    let _ = crate::compositor::plan_trace::take();
    crate::scene_metadata::EXECUTED_PASSES.with_borrow_mut(std::mem::take);
    let result = frame.draw(context);
    assert!(
        result.is_ok(),
        "whole frame after split must succeed: {result:?}"
    );
    let plans = crate::compositor::plan_trace::take();
    assert!(
        plans.iter().all(|plan| !plan.prefix),
        "whole frame must not inherit a prefix plan"
    );
    let executed = crate::scene_metadata::EXECUTED_PASSES.with_borrow_mut(std::mem::take);
    assert_eq!(
        executed
            .iter()
            .filter(|&&slot| slot == PassSlot::DeferredGbuffer)
            .count(),
        1,
        "whole frame must draw G-buffer once"
    );
}

fn run_fitted(capture: bool, writer: bool) {
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = super::super::context();
    let draw = Arc::new(AtomicBool::new(true));
    let checked = Arc::new(AtomicBool::new(false));
    let mut frame = if writer {
        super::normals::shared_frame(
            &context,
            super::super::deferred_depth_pixels::Members::NO_CARD,
            super::normals::Kind::Normals,
            &draw,
            &checked,
        )
    } else {
        super::normals::shared_frame_without_writer(&context, super::normals::Kind::Normals)
    };
    frame
        .scene
        .set_depth_fitting(&context, Some(fitted_settings()))
        .expect("enable interactive fitting");
    frame.split_expected.store(true, Ordering::SeqCst);
    let result = fitted_draw(&mut frame, &context, capture);
    assert!(result.is_ok(), "fitted split draw must succeed: {result:?}");
    if writer {
        assert!(
            checked.load(Ordering::SeqCst),
            "SSAO prepare must set the checked flag after reading normals"
        );
        assert_draws();
    } else {
        assert_no_writer_draws();
    }
    assert_products(&mut frame, &context, writer);
    let second = fitted_draw(&mut frame, &context, capture);
    assert!(
        second.is_ok(),
        "second fitted frame on the resident must succeed: {second:?}"
    );
    if writer {
        assert_draws();
        frame.split_expected.store(false, Ordering::SeqCst);
        frame
            .scene
            .set_depth_fitting(&context, None)
            .expect("disable fitting for whole-frame completion check");
        assert_whole_frame(&mut frame, &context);
    } else {
        assert_no_writer_draws();
    }
}

#[test]
fn frame_depth_fitted_interactive() {
    run_fitted(false, true);
}

#[test]
fn frame_depth_fitted_capture() {
    run_fitted(true, true);
}

#[test]
fn frame_depth_fitted_interactive_without_game_writer() {
    run_fitted(false, false);
}

#[test]
fn frame_depth_fitted_capture_without_game_writer() {
    run_fitted(true, false);
}

#[test]
fn frame_depth_fitted_refuses_targets_of_another_size() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = super::super::context();
    let mut frame =
        super::normals::shared_frame_without_writer(&context, super::normals::Kind::Normals);
    frame
        .scene
        .set_depth_fitting(&context, Some(fitted_settings()))
        .expect("enable interactive fitting");
    let first = fitted_draw(&mut frame, &context, false);
    assert!(first.is_ok(), "fitted split draw must succeed: {first:?}");
    let next_frame = |frame: &super::normals::SharedFrame| {
        frame
            .scene
            .depth_fitting
            .as_ref()
            .expect("fitting")
            .next_frame
    };
    let before = next_frame(&frame);
    let route = frame.scene.scene_mut().gbuffer_texture(0);
    let color = half_size(&context, frame.frame.targets().scene().texture());
    let depth = half_size(&context, frame.frame.targets().depth().texture());
    let expected = frame
        .frame
        .ssao
        .as_ref()
        .expect("metadata")
        .depth_resource();
    let refused = fitted_draw_into(&mut frame, &context, false, [&color, &depth]);
    assert!(
        matches!(
            &refused,
            Err(ShadowError::Schedule(FrameError::AttachmentView(resource))) if *resource == expected
        ),
        "targets of another size must be refused: {refused:?}"
    );
    assert!(
        crate::scene_metadata::EXECUTED_PASSES.with_borrow(Vec::is_empty),
        "a refused frame must not run a pass"
    );
    assert!(
        crate::compositor::plan_trace::take().is_empty(),
        "a refused frame must not submit a plan"
    );
    assert_eq!(
        before,
        next_frame(&frame),
        "a refusal must not advance the frame"
    );
    assert_eq!(
        route,
        frame.scene.scene_mut().gbuffer_texture(0),
        "a refusal must keep the route's targets"
    );
    let retried = fitted_draw(&mut frame, &context, false);
    assert!(retried.is_ok(), "the matching size must draw: {retried:?}");
    assert_no_writer_draws();
}
