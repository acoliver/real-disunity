use super::fixture::{Rig, SCENE_FORMAT, SIZE, quad_scene, view};
use super::shadowed::{capture_fit, shadowed};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use worldrunner_render_post::{
    BuildContext, DrawContext, FeatureDeclaration, FrameConfig, FrameError, FrameFeature,
    PrepareContext, PreparedFeature,
};
use worldrunner_render_scene::compositor::{
    FrameCamera, FrameCameraHandle, GameBuild, GameFeatureFactory, GamePasses,
};

#[derive(Clone)]
struct Reader {
    camera: FrameCameraHandle,
    seen: Arc<Mutex<Vec<FrameCamera>>>,
}

impl FrameFeature for Reader {
    fn declare(&self) -> FeatureDeclaration {
        FeatureDeclaration {
            passes: Vec::new(),
            effects: Vec::new(),
        }
    }

    fn build(&self, _: &BuildContext<'_>) -> Result<Box<dyn PreparedFeature>, FrameError> {
        Ok(Box::new(self.clone()))
    }
}

impl PreparedFeature for Reader {
    fn prepare(&mut self, _: &mut PrepareContext<'_>) -> Result<(), FrameError> {
        self.seen.lock().unwrap().push(self.camera.current()?);
        Ok(())
    }

    fn draw(
        &self,
        _: &DrawContext,
        _: &mut wgpu::RenderPass<'_>,
    ) -> worldrunner_render_post::DrawRecord {
        worldrunner_render_post::DrawRecord::none()
    }
}

struct Factory(Arc<Mutex<Vec<FrameCamera>>>);

impl GameFeatureFactory for Factory {
    fn name(&self) -> &'static str {
        "frame camera reader"
    }

    fn build(&self, context: &GameBuild<'_>) -> Result<Box<dyn FrameFeature>, FrameError> {
        Ok(Box::new(Reader {
            camera: context.camera.clone(),
            seen: self.0.clone(),
        }))
    }
}

#[derive(Default)]
struct ExtentFactory {
    configs: Arc<Mutex<Vec<FrameConfig>>>,
    built: Arc<Mutex<Vec<[u32; 2]>>>,
}

impl GameFeatureFactory for ExtentFactory {
    fn name(&self) -> &'static str {
        "extent camera reader"
    }

    fn targets(
        &self,
        frame: &FrameConfig,
    ) -> Vec<worldrunner_render_scene::compositor::TargetDeclaration> {
        self.configs.lock().unwrap().push(*frame);
        vec![
            worldrunner_render_scene::compositor::TargetDeclaration::new(
                "frame extent",
                wgpu::TextureFormat::Rgba8Unorm,
                worldrunner_render_scene::compositor::TargetExtent::Fixed(frame.size),
            ),
        ]
    }

    fn build(&self, context: &GameBuild<'_>) -> Result<Box<dyn FrameFeature>, FrameError> {
        let texture = context.targets.texture("frame extent")?;
        self.built
            .lock()
            .unwrap()
            .push([texture.width(), texture.height()]);
        Ok(Box::new(Reader {
            camera: context.camera.clone(),
            seen: Arc::new(Mutex::new(Vec::new())),
        }))
    }
}

impl ExtentFactory {
    fn check_declarations(&self, expected: FrameConfig, stage: &str) {
        let configs = std::mem::take(&mut *self.configs.lock().unwrap());
        assert!(!configs.is_empty(), "no declarations for {stage}");
        for config in configs {
            assert_eq!(config, expected, "{stage}");
        }
    }

    fn check_generation(&self, rig: &Rig, size: [u32; 2]) {
        let expected = FrameConfig::new(size, SCENE_FORMAT, 1);
        let settings = rig.renderer.configuration();
        assert_eq!(settings.frame, expected);
        self.check_declarations(expected, "install");
        assert_eq!(std::mem::take(&mut *self.built.lock().unwrap()), [size]);
        let _ = settings.allocations();
        self.check_declarations(expected, "budget");
        settings.validate(&rig.context, None).unwrap();
        self.check_declarations(expected, "validation");
    }
}

#[test]
fn configured_frames_rebuild_extent_targets_for_startup_and_resize() {
    let _session = worldrunner_render_scene::test_support::SceneTestSession::acquire();
    let factory = Arc::new(ExtentFactory::default());
    let mut rig = Rig::new(&quad_scene(), SIZE, |settings| {
        settings.game_passes = GamePasses::new().with(factory.clone());
    });
    rig.render().unwrap();
    factory.check_generation(&rig, SIZE);
    let resized = [80, 40];
    rig.resize(resized);
    rig.render().unwrap();
    factory.check_generation(&rig, resized);
}

struct PrefixFactory {
    prefix: Arc<Mutex<Vec<FrameCamera>>>,
    ordinary: Arc<Mutex<Vec<FrameCamera>>>,
}

impl GameFeatureFactory for PrefixFactory {
    fn name(&self) -> &'static str {
        "depth prefix camera reader"
    }

    fn build(&self, context: &GameBuild<'_>) -> Result<Box<dyn FrameFeature>, FrameError> {
        Ok(Box::new(Reader {
            camera: context.camera.clone(),
            seen: self.ordinary.clone(),
        }))
    }

    fn build_depth_prefix(
        &self,
        context: &GameBuild<'_>,
    ) -> Result<Option<Box<dyn FrameFeature>>, FrameError> {
        Ok(Some(Box::new(Reader {
            camera: context.camera.clone(),
            seen: self.prefix.clone(),
        })))
    }
}

#[test]
fn depth_prefix_and_ordinary_feature_read_each_drawn_frames_time() {
    let _session = worldrunner_render_scene::test_support::SceneTestSession::acquire();
    let prefix = Arc::new(Mutex::new(Vec::new()));
    let ordinary = Arc::new(Mutex::new(Vec::new()));
    let factory = Arc::new(PrefixFactory {
        prefix: prefix.clone(),
        ordinary: ordinary.clone(),
    });
    let (mut rig, mut scene) = shadowed(GamePasses::new().with(factory));
    let times = [
        Duration::from_nanos(11_123_456),
        Duration::from_nanos(22_654_321),
    ];
    for (frame, time) in (0..).zip(times) {
        rig.renderer.set_frame_time(time);
        capture_fit(&mut rig, &mut scene, frame);
    }
    let times_read = |seen: &Mutex<Vec<FrameCamera>>| {
        seen.lock()
            .unwrap()
            .iter()
            .map(|camera| camera.animation_time)
            .collect::<Vec<_>>()
    };
    assert_eq!(times_read(&prefix), times);
    assert_eq!(times_read(&ordinary), times);
    let expected = view(SIZE);
    for snapshots in [&prefix, &ordinary] {
        for camera in snapshots.lock().unwrap().iter() {
            assert_eq!(camera.scene_view, expected);
            assert_eq!(camera.view_projection, expected.view_projection_matrix());
            assert_eq!(
                camera.unjittered_view_projection,
                expected.view_projection_matrix()
            );
            assert_eq!(
                camera.view,
                expected.resolved_view().reconstruction_view_matrix()
            );
            assert_eq!(camera.raster_viewport, SIZE);
            assert_eq!(
                camera.scene_view.clip_distances_meters().map(f32::to_bits),
                [0.1, 10.0].map(f32::to_bits)
            );
        }
    }
}
fn rig() -> (Rig, Arc<Mutex<Vec<FrameCamera>>>) {
    let seen = Arc::new(Mutex::new(Vec::new()));
    let factory = Arc::new(Factory(seen.clone()));
    let rig = Rig::new(&quad_scene(), SIZE, |settings| {
        settings.game_passes = GamePasses::new().with(factory);
    });
    (rig, seen)
}

#[test]
fn drawn_game_pass_reads_exact_selected_nanoseconds() {
    let _session = worldrunner_render_scene::test_support::SceneTestSession::acquire();
    let (mut rig, seen) = rig();
    let expected = Duration::new(37, 918_273_645);
    rig.renderer.set_frame_time(expected);
    rig.render().unwrap();
    assert_eq!(seen.lock().unwrap()[0].animation_time, expected);
    let rounded = Duration::from_millis(6666);
    rig.renderer.set_frame_time(rounded);
    rig.render().unwrap();
    let camera = seen.lock().unwrap()[1];
    assert_eq!(camera.animation_time, rounded);
    assert_eq!(camera.animation_time_milliseconds, 6665);
}

#[test]
fn drawn_frames_read_their_own_selected_times() {
    let _session = worldrunner_render_scene::test_support::SceneTestSession::acquire();
    let (mut rig, seen) = rig();
    let times = [
        Duration::from_nanos(11_123_456),
        Duration::from_nanos(22_654_321),
    ];
    for time in times {
        rig.renderer.set_frame_time(time);
        rig.render().unwrap();
    }
    assert_eq!(
        seen.lock()
            .unwrap()
            .iter()
            .map(|camera| camera.animation_time)
            .collect::<Vec<_>>(),
        times
    );
}

#[test]
fn held_frame_camera_keeps_its_time_after_the_next_frame_is_selected() {
    let _session = worldrunner_render_scene::test_support::SceneTestSession::acquire();
    let (mut rig, seen) = rig();
    let first = Duration::from_nanos(100_000_001);
    let second = Duration::from_nanos(200_000_002);
    rig.renderer.set_frame_time(first);
    rig.render().unwrap();
    let held = seen.lock().unwrap()[0];
    rig.renderer.set_frame_time(second);
    rig.render().unwrap();
    assert_eq!(held.animation_time, first);
    assert_eq!(seen.lock().unwrap()[1].animation_time, second);
}

#[test]
fn no_selected_time_uses_the_drawn_uniform_milliseconds_without_float_conversion() {
    let _session = worldrunner_render_scene::test_support::SceneTestSession::acquire();
    let (mut rig, seen) = rig();
    rig.render_with_animation_milliseconds(0).unwrap();
    rig.render_with_animation_milliseconds(6666).unwrap();
    assert_eq!(
        seen.lock()
            .unwrap()
            .iter()
            .map(|camera| camera.animation_time)
            .collect::<Vec<_>>(),
        [Duration::ZERO, Duration::from_millis(6666)]
    );
}
