//! Presents a run of uncapped frames through a real window with two and with three frames in
//! flight. The submission lane presents each drawable after the frame's submit, while the event
//! thread already records the next frame; wgpu allows one acquired drawable per surface, so the
//! next drawable may only be acquired once the lane has presented the previous one.
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;
use worldrunner_render_plan::{
    MaterialHandle, MeshHandle, RenderScene, SceneAlphaMode, SceneCamera, SceneGeometry,
    SceneMaterial, SceneMaterialParts, SceneMesh, SceneMeshLod, SceneObject, SceneParts,
    SceneResources, SceneTexture, SceneTransform, SceneVertex, TexelFormat, TextureColorSpace,
    TextureHandle,
};
use worldrunner_render_scene::CameraPose;
use worldrunner_scene_viewer::{
    FrameProfile, OrbitLimits, RetainedDriver, RetainedEvent, RetainedEventHost, RetainedHost,
    RetainedTick, ViewerOptions, ViewerStart,
};

const FRAMES: u64 = 240;
/// Distinct meshes, so every frame carries enough draws that the lane is still finishing one
/// frame when the event thread admits the next.
const GRID: [i64; 2] = [32, 24];
/// Presented and offscreen frames so far, for the deadline's report.
static PRESENTED: AtomicU64 = AtomicU64::new(0);
static OFFSCREEN: AtomicU64 = AtomicU64::new(0);

#[derive(Default)]
struct Driver {
    presented: u64,
    offscreen: u64,
}
impl RetainedDriver for Driver {
    fn update(&mut self, _: &mut RetainedHost, _: &RetainedTick) -> Result<(), String> {
        Ok(())
    }
    fn event(
        &mut self,
        host: &mut RetainedEventHost<'_>,
        event: &RetainedEvent,
    ) -> Result<(), String> {
        match event {
            RetainedEvent::Presented { .. } => self.presented += 1,
            RetainedEvent::RenderedOffscreen { .. } => self.offscreen += 1,
            _ => {}
        }
        PRESENTED.store(self.presented, Ordering::Relaxed);
        OFFSCREEN.store(self.offscreen, Ordering::Relaxed);
        if self.presented == FRAMES {
            host.request_exit();
        }
        Ok(())
    }
}

/// Set only on the child processes `main` starts, to the frames in flight that child checks.
const CHILD_FRAMES_IN_FLIGHT: &str = "PRESENTED_FRAMES_CHILD_FRAMES_IN_FLIGHT";

// Native event-loop construction must run on the executable's main thread, once per process, so
// each frame count runs in a child process of its own.
fn main() {
    // The test runner may pass its own arguments (filters, `--nocapture`), so the child's frame
    // count travels in the environment, which only this parent sets.
    let Some(frames_in_flight) = std::env::var_os(CHILD_FRAMES_IN_FLIGHT) else {
        for frames_in_flight in ["2", "3"] {
            let status = std::process::Command::new(std::env::current_exe().unwrap())
                .env(CHILD_FRAMES_IN_FLIGHT, frames_in_flight)
                .status()
                .unwrap();
            assert!(
                status.success(),
                "{frames_in_flight} frames in flight: {status}"
            );
        }
        return;
    };
    let frames_in_flight: usize = frames_in_flight.to_str().unwrap().parse().unwrap();
    std::thread::spawn(move || {
        std::thread::sleep(Duration::from_mins(3));
        eprintln!(
            "{frames_in_flight} frames in flight: deadline exceeded with {} presented and {} \
             offscreen frames (an occluded window presents none)",
            PRESENTED.load(Ordering::Relaxed),
            OFFSCREEN.load(Ordering::Relaxed),
        );
        std::process::exit(1);
    });
    let mut driver = Driver::default();
    let result = RetainedHost::new(scene(), options(frames_in_flight))
        .unwrap()
        .run(ViewerStart::new().unwrap(), &mut driver);
    eprintln!(
        "{frames_in_flight} frames in flight: {} presented, {} offscreen",
        driver.presented, driver.offscreen
    );
    result.unwrap();
    // The other frames in flight may already be presented when the driver asks to exit, and each
    // presented frame is reported.
    let most = FRAMES + frames_in_flight as u64 - 1;
    assert!(
        (FRAMES..=most).contains(&driver.presented),
        "{} presented frames, expected {FRAMES} to {most}",
        driver.presented
    );
}

fn scene() -> RenderScene {
    let texture = SceneTexture::Texels {
        format: TexelFormat::Rgba8Unorm,
        color_space: TextureColorSpace::Srgb,
        width: 1,
        height: 1,
        mips: 1,
        bytes: vec![200; 4].into(),
    };
    let material = SceneMaterial::new(SceneMaterialParts {
        albedo: TextureHandle::from_raw(0),
        normal: None,
        roughness_metallic: None,
        ambient_occlusion: None,
        self_illumination: None,
        roughness_micro: 1_000_000,
        metalness_micro: 0,
        alpha_mode: SceneAlphaMode::Opaque,
        double_sided: true,
    })
    .unwrap();
    let mut meshes = Vec::new();
    let mut objects = Vec::new();
    for row in 0..GRID[1] {
        for column in 0..GRID[0] {
            let [x, y] = [(column - GRID[0] / 2) * 120, (row - GRID[1] / 2) * 120];
            let vertices = [[0, 0], [100, 0], [100, 100], [0, 100]]
                .into_iter()
                .map(|[dx, dy]| SceneVertex {
                    tangent_micro: None,
                    position_millimeters: [x + dx, y + dy, 0],
                    normal_micro: [0, 0, 1_000_000],
                    texcoord_micro: [0, 0],
                })
                .collect();
            meshes.push(
                SceneMesh::new(vec![
                    SceneMeshLod::new(0, vertices, vec![0, 1, 2, 0, 2, 3], None).unwrap(),
                ])
                .unwrap(),
            );
            objects.push(SceneObject::new(
                SceneTransform::IDENTITY,
                MeshHandle::from_raw(u32::try_from(meshes.len() - 1).unwrap()),
                MaterialHandle::from_raw(0),
            ));
        }
    }
    RenderScene::new(SceneParts {
        resources: SceneResources::new(vec![texture], vec![material]).unwrap(),
        geometry: SceneGeometry::new(meshes, objects).unwrap(),
        terrain: None,
        effects: None,
    })
    .unwrap()
}

fn options(frames_in_flight: usize) -> ViewerOptions {
    ViewerOptions {
        activity_reason: worldrunner_scene_viewer::ActivityReason::default(),
        capture_pool: worldrunner_scene_viewer::CapturePoolPolicy::default(),
        window_size_unit: worldrunner_scene_viewer::WindowSizeUnit::Physical,
        window_mode: worldrunner_scene_viewer::WindowMode::default(),
        camera_convention: worldrunner_camera::ViewConvention::RIGHT_HANDED,
        frame_profile: FrameProfile::Hdr {
            samples: 1,
            tone_map: worldrunner_scene_viewer::ToneMap::Clamp,
        },
        frames_in_flight,
        present_mode: wgpu::PresentMode::AutoNoVsync,
        desired_maximum_frame_latency: 2,
        texture_tiers: None,
        gpu_timing: false,
        adapter_callback: None,
        ssr: None,
        render_clock: worldrunner_scene_viewer::RenderClock::default(),
        game: worldrunner_scene_viewer::GameRendering::default(),
        title: "Presented frames regression".into(),
        size: [800, 600],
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
