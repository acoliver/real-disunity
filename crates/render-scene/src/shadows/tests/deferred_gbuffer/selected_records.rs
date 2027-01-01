use super::*;
use crate::draw::{DeclaredFrame, DeclaredFrameSource, DeclaredFrameView};
use crate::object::InstanceGroup;
use parking_lot::Mutex;
use std::sync::Arc;

pub(super) struct SelectedSource(pub(super) Mutex<DeclaredFrame>);

impl DeclaredFrameSource for SelectedSource {
    fn select(
        &self,
        _view: &DeclaredFrameView<'_>,
    ) -> Result<DeclaredFrame, worldrunner_render_post::FrameError> {
        Ok(self.0.lock().clone())
    }
}

pub(super) fn selected_frame(groups: Vec<InstanceGroup>) -> DeclaredFrame {
    DeclaredFrame {
        groups,
        constants: Vec::new(),
    }
}

pub(super) fn selected_renderer(
    context: &GpuContext,
    source: Arc<SelectedSource>,
    programs: &GameMaterialPrograms,
) -> ShadowedScene {
    let scene = super::declared_casters::declared_scene_without_declared_placements();
    let mut renderer = shadowed(context, &scene, settings()).unwrap();
    renderer
        .scene_mut()
        .set_game_material_programs(programs)
        .unwrap();
    renderer
        .scene_mut()
        .set_deferred_route(Some(route().with_group_source(source)));
    renderer
}
use crate::shadows::tests::render_views;

struct ChangingRecords {
    frame: Mutex<DeclaredFrame>,
    selects: std::sync::atomic::AtomicUsize,
}

impl DeclaredFrameSource for ChangingRecords {
    fn select(
        &self,
        _view: &DeclaredFrameView<'_>,
    ) -> Result<DeclaredFrame, worldrunner_render_post::FrameError> {
        self.selects
            .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        Ok(self.frame.lock().clone())
    }
}

fn records_renderer(context: &GpuContext, source: Arc<dyn DeclaredFrameSource>) -> ShadowedScene {
    let mut programs = GameMaterialPrograms::default();
    programs.register(super::groups::group_program());
    let scene = super::declared_casters::declared_scene_without_declared_placements();
    let mut renderer = shadowed(context, &scene, settings()).unwrap();
    renderer
        .scene_mut()
        .set_game_material_programs(&programs)
        .unwrap();
    renderer
        .scene_mut()
        .set_deferred_route(Some(route().with_group_source(source)));
    renderer
}

fn records_pixels(renderer: &mut ShadowedScene, context: &GpuContext) -> Vec<[u8; 4]> {
    frame(renderer, context);
    let texture = renderer.scene_mut().gbuffer_texture(0).unwrap();
    read_rgba8(context, &texture)
}

fn source_frame(groups: Vec<InstanceGroup>) -> DeclaredFrame {
    DeclaredFrame {
        groups,
        constants: Vec::new(),
    }
}

fn left_group(colour: [f32; 4]) -> InstanceGroup {
    super::group_behavior::group(
        82,
        colour,
        -0.45,
        [
            glam::Vec3::new(-0.8, -0.3, -0.3),
            glam::Vec3::new(-0.1, 0.3, 0.3),
        ],
    )
}

fn right_group(colour: [f32; 4]) -> InstanceGroup {
    super::group_behavior::group(
        83,
        colour,
        0.45,
        [
            glam::Vec3::new(0.1, -0.3, -0.3),
            glam::Vec3::new(0.8, 0.3, 0.3),
        ],
    )
}

#[test]
fn sourced_records_follow_grow_reorder_and_empty_frames_once_each() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = context();
    let source = Arc::new(ChangingRecords {
        frame: Mutex::new(source_frame(vec![super::group_behavior::group(
            81,
            [1.0, 0.0, 0.0, 1.0],
            0.0,
            [glam::Vec3::splat(-0.3), glam::Vec3::splat(0.3)],
        )])),
        selects: std::sync::atomic::AtomicUsize::new(0),
    });
    let mut renderer = records_renderer(&context, source.clone());
    assert!(records_pixels(&mut renderer, &context).contains(&[255, 0, 0, 255]));
    *source.frame.lock() = source_frame(vec![
        left_group([0.0, 1.0, 0.0, 1.0]),
        right_group([0.0, 0.0, 1.0, 1.0]),
    ]);
    let grown = records_pixels(&mut renderer, &context);
    assert!(grown.contains(&[0, 255, 0, 255]));
    assert!(grown.contains(&[0, 0, 255, 255]));
    *source.frame.lock() = source_frame(vec![
        right_group([1.0, 1.0, 0.0, 1.0]),
        left_group([1.0, 0.0, 1.0, 1.0]),
    ]);
    let reordered = records_pixels(&mut renderer, &context);
    assert!(reordered.contains(&[255, 255, 0, 255]));
    assert!(reordered.contains(&[255, 0, 255, 255]));
    *source.frame.lock() = source_frame(Vec::new());
    assert!(
        records_pixels(&mut renderer, &context)
            .iter()
            .all(|pixel| *pixel == [0; 4])
    );
    assert_eq!(source.selects.load(std::sync::atomic::Ordering::Relaxed), 4);
}

/// A scene whose effects ask for the depth prepass, without an object that could hide a group.
pub(super) fn prepass_scene() -> RenderScene {
    use super::super::deferred_depth_pixels::{Members, mixed_scene_at};
    mixed_scene_at(Members::BACKGROUND, [-457, 0, 2000])
}

pub(super) fn prepass_renderer(
    context: &GpuContext,
    scene: &RenderScene,
    programs: &GameMaterialPrograms,
) -> ShadowedScene {
    let mut renderer = super::super::deferred_depth_pixels::make_renderer(context, scene);
    renderer.set_depth_fitting(context, None).unwrap();
    renderer
        .scene_mut()
        .set_game_material_programs(programs)
        .unwrap();
    renderer
}

/// The scheduler of `scene`'s prepass, with the route of `gpu` registered. A route that shares
/// the frame depth is refused by a scheduler without a prepass.
pub(super) fn prepass_scheduler(
    context: &GpuContext,
    scene: &RenderScene,
    gpu: &crate::draw::SceneGpu,
) -> crate::compositor::FrameRenderer {
    let mut scheduler = super::super::shadowed_capture::frame(context, scene, &view());
    if !gpu.uses_frame_depth() {
        scheduler.independent_depth_for_test(context.device());
    }
    gpu.register_deferred_route(&mut scheduler);
    scheduler
}

/// The first G-buffer target after one frame of `scene` through its prepass scheduler.
pub(super) fn prepass_pixels(
    context: &GpuContext,
    scene: &RenderScene,
    renderer: &mut ShadowedScene,
) -> Vec<[u8; 4]> {
    let mut scheduler = prepass_scheduler(context, scene, renderer.scene_mut());
    let (color, depth) = crate::offscreen::scheduler::scene_attachments(&scheduler).unwrap();
    render_views(
        renderer,
        &mut scheduler,
        context,
        &view(),
        crate::compositor::ColorDepth {
            color: &color,
            depth: &depth,
        },
    )
    .unwrap();
    read_rgba8(context, &renderer.scene_mut().gbuffer_texture(0).unwrap())
}

fn scheduled_depth_pixels(
    context: &GpuContext,
    source: Arc<ChangingRecords>,
    shared_depth: bool,
) -> Vec<[u8; 4]> {
    let scene = prepass_scene();
    let mut programs = GameMaterialPrograms::default();
    programs.register(super::groups::group_program());
    let mut renderer = prepass_renderer(context, &scene, &programs);
    let mut route = route().with_group_source(source);
    if shared_depth {
        route = route.with_frame_depth();
    }
    renderer.scene_mut().set_deferred_route(Some(route));
    prepass_pixels(context, &scene, &mut renderer)
}

#[test]
fn shared_and_independent_depth_select_once_and_keep_sourced_groups_visible() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = context();
    let selected = super::group_behavior::group(
        91,
        [0.2, 0.6, 0.8, 1.0],
        0.0,
        [glam::Vec3::splat(100.0), glam::Vec3::splat(101.0)],
    );
    let independent_source = Arc::new(ChangingRecords {
        frame: Mutex::new(source_frame(vec![selected.clone()])),
        selects: std::sync::atomic::AtomicUsize::new(0),
    });
    let independent_pixels = scheduled_depth_pixels(&context, independent_source.clone(), false);
    assert!(independent_pixels.contains(&[51, 153, 204, 255]));
    assert_eq!(
        independent_source
            .selects
            .load(std::sync::atomic::Ordering::Relaxed),
        1
    );

    let shared_source = Arc::new(ChangingRecords {
        frame: Mutex::new(source_frame(vec![selected])),
        selects: std::sync::atomic::AtomicUsize::new(0),
    });
    let shared_pixels = scheduled_depth_pixels(&context, shared_source.clone(), true);
    assert_eq!(shared_pixels, independent_pixels);
    assert_eq!(
        shared_source
            .selects
            .load(std::sync::atomic::Ordering::Relaxed),
        1
    );
}

struct AnimationTimeSource {
    observed: Mutex<Vec<std::time::Duration>>,
}

impl DeclaredFrameSource for AnimationTimeSource {
    fn select(
        &self,
        view: &DeclaredFrameView<'_>,
    ) -> Result<DeclaredFrame, worldrunner_render_post::FrameError> {
        self.observed.lock().push(view.animation_time);
        Ok(source_frame(Vec::new()))
    }
}

#[test]
fn declared_frame_view_animation_time_reaches_a_shadowed_route() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = context();
    let selected = std::time::Duration::from_nanos(12_345_678);
    let source = Arc::new(AnimationTimeSource {
        observed: Mutex::new(Vec::new()),
    });
    let mut renderer = records_renderer(&context, source.clone());
    let target = OffscreenTarget::new(context.device(), view().viewport()).unwrap();
    let mut scheduler = crate::compositor::FrameRenderer::new(context.device());
    scheduler.set_frame_time(selected);
    render_target(&mut renderer, &mut scheduler, &context, &view(), &target).unwrap();
    assert_eq!(source.observed.lock().as_slice(), [selected]);
}

/// A route that shares the frame's depth needs a scene with a depth prepass.
#[test]
fn declared_frame_view_animation_time_reaches_a_shadowed_frame_depth_route() {
    use super::super::deferred_depth_pixels::{Members, make_renderer, mixed_scene};
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = context();
    let selected = std::time::Duration::from_nanos(12_345_678);
    let source = Arc::new(AnimationTimeSource {
        observed: Mutex::new(Vec::new()),
    });
    let scene = mixed_scene(Members::STOCK);
    let view = super::super::impostor::camera();
    let mut renderer = make_renderer(&context, &scene);
    renderer.set_depth_fitting(&context, None).unwrap();
    renderer.scene_mut().set_deferred_route(Some(
        route().with_frame_depth().with_group_source(source.clone()),
    ));
    let mut scheduler = super::super::shadowed_capture::frame(&context, &scene, &view);
    scheduler.set_frame_time(selected);
    let attachment = |name, texture| {
        worldrunner_render_post::AttachmentView::new(
            worldrunner_render_post::ResourceRef::new(name),
            texture,
        )
        .unwrap()
    };
    let color = attachment("scene color", scheduler.targets().scene().texture());
    let depth = attachment("scene depth", scheduler.targets().depth().texture());
    let attachments = crate::compositor::ColorDepth {
        color: &color,
        depth: &depth,
    };
    render_views(&mut renderer, &mut scheduler, &context, &view, attachments).unwrap();
    assert_eq!(source.observed.lock().as_slice(), [selected]);
}

#[test]
fn declared_frame_view_animation_time_reaches_an_unshadowed_scene() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = context();
    let selected = std::time::Duration::from_nanos(12_345_678);
    let source = Arc::new(AnimationTimeSource {
        observed: Mutex::new(Vec::new()),
    });
    let scene = super::declared_casters::declared_scene_without_declared_placements();
    let pipelines = crate::renderer::ScenePipelines::new(
        context.device(),
        crate::renderer::ScenePipelineOptions::new(OffscreenTarget::COLOR_FORMAT, 1),
    )
    .unwrap();
    let mut gpu = crate::test_support::upload_scene(
        context.device(),
        context.submission(),
        &scene,
        &pipelines,
    )
    .unwrap();
    let mut programs = GameMaterialPrograms::default();
    programs.register(super::groups::group_program());
    gpu.set_game_material_programs(&programs).unwrap();
    gpu.set_deferred_route(Some(route().with_group_source(source.clone())));
    let target = OffscreenTarget::new(context.device(), view().viewport()).unwrap();
    let mut scheduler = crate::compositor::FrameRenderer::new(context.device());
    scheduler.set_frame_time(selected);
    let frame = crate::frame::FrameUniform::new(&view(), scene.effects()).unwrap();
    context
        .submission()
        .prepare(context.device(), |encoder, _| {
            scheduler.encoding().encode_scene(
                context.device(),
                encoder,
                crate::compositor::PrefixScene {
                    gpu: &mut gpu,
                    pipelines: &pipelines,
                },
                crate::compositor::ColorDepth {
                    color: &target.color_attachment(),
                    depth: &target.depth_attachment(),
                },
                frame,
            )
        })
        .unwrap()
        .submit()
        .unwrap();
    assert_eq!(source.observed.lock().as_slice(), [selected]);
}
