use std::time::Duration;
use worldrunner_render_gpu::configuration::ConfigurationError;
use worldrunner_render_plan::{
    RenderScene, SceneCamera, SceneGeometry, SceneParts, SceneResources,
};
use worldrunner_render_scene::CameraPose;
use worldrunner_scene_viewer::{
    CapturePoolPolicy, FrameProfile, OrbitLimits, RenderClock, RetainedDriver, RetainedHost,
    RetainedTick, ViewerError, ViewerOptions, ViewerStart,
};

struct Driver(bool);
impl RetainedDriver for Driver {
    fn update(&mut self, _: &mut RetainedHost, _: &RetainedTick) -> Result<(), String> {
        self.0 = true;
        Err("presentation startup reached".into())
    }
}

// Native event-loop construction must run on the executable's main thread.
fn main() {
    // The GPU shard may pass libtest flags even to this harness-free binary.
    let args = std::env::args().collect::<Vec<_>>();
    let reject = args.iter().any(|arg| arg == "--reject");
    if args.iter().any(|arg| arg == "--shared-enough") {
        return run_shared_authority(false);
    }
    if args.iter().any(|arg| arg == "--shared-one-byte") {
        return run_shared_authority(true);
    }
    if !reject {
        for mode in ["--reject", "--shared-one-byte", "--shared-enough"] {
            let status = std::process::Command::new(std::env::current_exe().unwrap())
                .arg(mode)
                .status()
                .unwrap();
            assert!(status.success(), "desktop startup {mode}: {status}");
        }
    }
    start_watchdog();
    let scene = scene();
    let mut driver = Driver(false);
    let options = options();
    let mut start = ViewerStart::new().unwrap();
    let census = if reject {
        let (_, authority) = start
            .gpu()
            .device(
                &options,
                &worldrunner_render_gpu::device::DeviceRequirements::default(),
            )
            .unwrap();
        let census = authority.census().clone();
        census.set_capacity(1);
        Some(census)
    } else {
        None
    };
    let result = RetainedHost::new(scene, options)
        .unwrap()
        .run(start, &mut driver);
    if reject {
        assert!(!driver.0);
        assert!(matches!(result,
            Err(ViewerError::Configuration(ConfigurationError::Memory(refusal)))
            if refusal.bytes > refusal.free && refusal.free == 1));
        assert_eq!(census.unwrap().snapshot().total(), 0);
    } else {
        assert!(driver.0);
        assert!(matches!(result, Err(ViewerError::Driver(message))
            if message == "presentation startup reached"));
    }
}

fn start_watchdog() {
    std::thread::spawn(|| {
        std::thread::sleep(Duration::from_secs(30));
        eprintln!("presentation desktop test exceeded its deadline");
        std::process::exit(1);
    });
}

fn run_shared_authority(reject: bool) {
    start_watchdog();
    let scene = scene();
    let options = shared_options();
    let capacity = if reject { 1 } else { 64 * 1024 * 1024 };
    let mut start = ViewerStart::new().unwrap();
    let (_, authority) = start
        .gpu()
        .device(
            &options,
            &worldrunner_render_gpu::device::DeviceRequirements::default(),
        )
        .unwrap();
    let census = authority.census();
    let baseline = census.snapshot();
    assert_eq!(baseline.total(), 0);
    census.set_capacity(capacity);
    let mut driver = Driver(false);
    let result = RetainedHost::new(scene, options)
        .unwrap()
        .run(start, &mut driver);
    if reject {
        assert!(!driver.0);
        assert!(
            matches!(&result,
                Err(ViewerError::Configuration(ConfigurationError::Memory(refusal)))
                if refusal.bytes > refusal.free && refusal.free == 1),
            "expected a census refusal, got {result:?}"
        );
    } else {
        assert!(driver.0, "expected the driver to run, got {result:?}");
        assert!(
            matches!(&result, Err(ViewerError::Driver(message))
                if message == "presentation startup reached"),
            "expected the driver's own error, got {result:?}"
        );
    }
    assert_eq!(census.snapshot(), baseline);
    assert_eq!(census.free(), Some(capacity));
}

fn scene() -> RenderScene {
    RenderScene::new(SceneParts {
        resources: SceneResources::new(vec![], vec![]).unwrap(),
        geometry: SceneGeometry::new(vec![], vec![]).unwrap(),
        terrain: None,
        effects: None,
    })
    .unwrap()
}

fn shared_options() -> ViewerOptions {
    let mut options = options();
    options.capture_pool = CapturePoolPolicy::Fixed(1536 * 1024 * 1024);
    options
}

fn options() -> ViewerOptions {
    ViewerOptions {
        activity_reason: worldrunner_scene_viewer::ActivityReason::default(),
        capture_pool: worldrunner_scene_viewer::CapturePoolPolicy::default(),
        window_size_unit: worldrunner_scene_viewer::WindowSizeUnit::default(),
        window_mode: worldrunner_scene_viewer::WindowMode::default(),
        camera_convention: worldrunner_camera::ViewConvention::RIGHT_HANDED,
        frame_profile: FrameProfile::Hdr {
            samples: 1,
            tone_map: worldrunner_scene_viewer::ToneMap::Clamp,
        },
        frames_in_flight: 2,
        present_mode: wgpu::PresentMode::Fifo,
        desired_maximum_frame_latency: 2,
        texture_tiers: None,
        gpu_timing: false,
        adapter_callback: None,
        ssr: None,
        render_clock: RenderClock::default(),
        game: worldrunner_scene_viewer::GameRendering::default(),
        title: "Presentation census regression".into(),
        size: [8, 8],
        camera: SceneCamera {
            vertical_fov_millidegrees: 60_000,
            near_plane_millimeters: 100,
            far_plane_millimeters: 1_000_000,
        },
        pose: CameraPose {
            eye_millimeters: [0, -2000, 2000],
            target_millimeters: [0; 3],
        },
        orbit: OrbitLimits {
            min_distance_millimeters: 100.0,
            max_distance_millimeters: 10_000.0,
            min_elevation_radians: -1.4,
            max_elevation_radians: 1.4,
        },
        shadows: None,
    }
}
