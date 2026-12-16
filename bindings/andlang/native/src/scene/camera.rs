use worldrunner::scene::{
    gpu::{CameraPose, shadows::DirectionalShadowSettings},
    plan::SceneCamera,
    viewer::{
        ActivityReason, CapturePoolPolicy, FrameProfile, OrbitLimits, PresentMode,
        PresentationBudget, ToneMap, ViewerOptions, WindowMode, WindowSizeUnit,
    },
};

const DEFAULT_CAMERA: [i32; 4] = [-11_000, 15_500, 0, 44];
const FAR_PLANE_MM: u32 = 1_000_000;

#[derive(Clone, Copy)]
pub(super) struct CameraSetup {
    pub pose: CameraPose,
    pub lens: SceneCamera,
    pub orbit: OrbitLimits,
}

impl CameraSetup {
    pub fn from_frame(camera: [i32; 4]) -> Result<Self, String> {
        let [eye_y, eye_z, target_z, fov_degrees] = if camera == [0; 4] {
            DEFAULT_CAMERA
        } else {
            camera
        };
        if !(1..180).contains(&fov_degrees) {
            return Err(format!(
                "camera field of view must be in 1..180 degrees, got {fov_degrees}"
            ));
        }
        let pose = CameraPose {
            eye_millimeters: [0, i64::from(eye_y), i64::from(eye_z)],
            target_millimeters: [0, 0, i64::from(target_z)],
        };
        let lens = SceneCamera {
            vertical_fov_millidegrees: u32::try_from(fov_degrees)
                .expect("validated positive field of view")
                * 1_000,
            near_plane_millimeters: 100,
            far_plane_millimeters: FAR_PLANE_MM,
        };
        lens.validate().map_err(|error| error.to_string())?;
        let vertical_delta = i64::from(eye_z) - i64::from(target_z);
        let distance = f64::from(eye_y).hypot(vertical_delta as f64);
        let elevation = (vertical_delta as f64).atan2(f64::from(eye_y).abs());
        if distance < 10.0 || elevation.abs() >= 1.47 {
            return Err(
                "camera must be at least 10 mm from its target and away from a vertical pole"
                    .into(),
            );
        }
        Ok(Self {
            pose,
            lens,
            orbit: OrbitLimits {
                min_distance_millimeters: 10.0,
                max_distance_millimeters: 1.0e12,
                min_elevation_radians: -1.47,
                max_elevation_radians: 1.47,
            },
        })
    }
}

pub(super) fn viewer_options(
    title: &str,
    width: u32,
    height: u32,
    camera: CameraSetup,
) -> ViewerOptions {
    ViewerOptions {
        activity_reason: ActivityReason::default(),
        presentation_budget: PresentationBudget::default().into(),
        capture_pool: CapturePoolPolicy::default(),
        camera_convention: worldrunner::scene::camera::ViewConvention::RIGHT_HANDED,
        ssr: None,
        title: title.to_owned(),
        window_size_unit: WindowSizeUnit::default(),
        window_mode: WindowMode::default(),
        size: [width, height],
        pose: camera.pose,
        camera: camera.lens,
        orbit: camera.orbit,
        shadows: Some(DirectionalShadowSettings {
            focus_meters: [0.0, 0.0, 0.0].into(),
            half_extent_meters: 36.0,
            depth_half_extent_meters: 40.0,
            resolution: 1_024,
            depth_bias: 0.001,
            normal_bias_meters: 0.01,
            refresh_policy: worldrunner::scene::gpu::shadows::CascadeRefreshPolicy::default(),
        }),
        frame_profile: FrameProfile::Hdr {
            samples: 1,
            tone_map: ToneMap::Filmic,
        },
        frames_in_flight: 2,
        gpu_timing: false,
        present_mode: PresentMode::Fifo,
        desired_maximum_frame_latency: 2,
        texture_tiers: None,
        adapter_callback: None,
        render_clock: worldrunner::scene::viewer::RenderClock::default(),
        game: worldrunner::scene::viewer::GameRendering::default(),
    }
}
