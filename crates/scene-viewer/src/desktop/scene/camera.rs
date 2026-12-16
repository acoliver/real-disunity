use crate::{
    ActivityReason, CapturePoolPolicy, OrbitLimits, PresentationBudget, RenderClock, ToneMap,
    ViewerOptions, WindowMode, WindowSizeUnit, desktop::Camera,
};
use worldrunner_render_plan::SceneCamera;
use worldrunner_render_scene::CameraPose;

#[derive(Clone, Copy)]
pub(super) struct Setup {
    pub pose: CameraPose,
    pub lens: SceneCamera,
}

pub(super) fn setup(camera: Camera) -> Result<Setup, String> {
    if !(1..180).contains(&camera.fov) {
        return Err(format!(
            "camera field of view must be in 1..180 degrees, got {}",
            camera.fov
        ));
    }
    if camera.eye == camera.target {
        return Err("camera eye and target must differ".into());
    }
    let pose = CameraPose {
        eye_millimeters: camera.eye.map(i64::from),
        target_millimeters: camera.target.map(i64::from),
    };
    let lens = SceneCamera {
        vertical_fov_millidegrees: u32::try_from(camera.fov).expect("validated camera fov") * 1_000,
        near_plane_millimeters: 100,
        far_plane_millimeters: 1_000_000,
    };
    lens.validate().map_err(|error| error.to_string())?;
    Ok(Setup { pose, lens })
}

pub(super) fn viewer_options(
    title: &str,
    size: [u32; 2],
    camera: Setup,
    shadow_extent: u32,
) -> ViewerOptions {
    ViewerOptions {
        activity_reason: ActivityReason::default(),
        presentation_budget: PresentationBudget::default().into(),
        capture_pool: CapturePoolPolicy::default(),
        window_size_unit: WindowSizeUnit::default(),
        window_mode: WindowMode::default(),
        camera_convention: worldrunner_camera::ViewConvention::RIGHT_HANDED,
        frame_profile: crate::FrameProfile::Hdr {
            samples: 1,
            tone_map: ToneMap::Filmic,
        },
        frames_in_flight: 2,
        present_mode: wgpu::PresentMode::Fifo,
        desired_maximum_frame_latency: 2,
        texture_tiers: None,
        gpu_timing: false,
        adapter_callback: None,
        ssr: None,
        render_clock: RenderClock::default(),
        game: crate::GameRendering::default(),
        camera: camera.lens,
        title: title.to_owned(),
        size,
        pose: camera.pose,
        orbit: OrbitLimits {
            min_distance_millimeters: 10.0,
            max_distance_millimeters: 1.0e12,
            min_elevation_radians: -1.47,
            max_elevation_radians: 1.47,
        },
        shadows: (shadow_extent > 0).then(|| {
            let extent = glam::UVec2::splat(shadow_extent).as_vec2().x / 1000.0;
            worldrunner_render_scene::shadows::DirectionalShadowSettings {
                focus_meters: glam::I64Vec3::from_array(camera.pose.target_millimeters).as_vec3()
                    / 1000.0,
                half_extent_meters: extent,
                depth_half_extent_meters: extent,
                resolution: 1024,
                depth_bias: 0.001,
                normal_bias_meters: 0.01,
                refresh_policy: worldrunner_render_scene::shadows::CascadeRefreshPolicy::default(),
            }
        }),
    }
}
