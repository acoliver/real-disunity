use super::*;
use crate::object::{GroupData, GroupDraw, InstanceGroup, Winding};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use worldrunner_render_plan::SkinPoseHandle;

struct ChangingSource {
    calls: AtomicUsize,
    fail: AtomicBool,
    empty: AtomicBool,
}

impl DeclaredFrameSource for ChangingSource {
    fn select(&self, input: &DeclaredFrameView<'_>) -> Result<DeclaredFrame, FrameError> {
        if self.fail.load(Ordering::Relaxed) {
            return Err(FrameError::FeaturePreparation {
                feature: "test group source",
                reason: "selection failed".into(),
            });
        }
        let call = self.calls.fetch_add(1, Ordering::Relaxed);
        let camera_x = u8::try_from(input.camera.camera_position_millimeters[0] / 1_000)
            .expect("test camera remains in range");
        let pose = input.poses.current_start(SkinPoseHandle::from_raw(0));
        let groups = if self.empty.load(Ordering::Relaxed) {
            Vec::new()
        } else {
            vec![group(
                u64::try_from(call).unwrap()
                    + u64::from(pose.unwrap_or_default())
                    + u64::try_from(input.camera.camera_position_millimeters[0]).unwrap(),
            )]
        };
        Ok(DeclaredFrame {
            groups,
            constants: vec![DeclaredChoiceConstants {
                format: 1,
                choice: 0,
                scene: Arc::from([camera_x]),
                frame: Arc::from([u8::try_from(pose.unwrap_or_default()).unwrap()]),
            }],
        })
    }
}

fn group(id: u64) -> InstanceGroup {
    InstanceGroup {
        id,
        format: 1,
        choice: 0,
        bounds: [glam::Vec3::ZERO, glam::Vec3::ONE],
        count: 1,
        data: GroupData::Uniform {
            semantic: worldrunner_render_program::binding::EngineSemantic::named("group.data"),
            prefix: Arc::from([u8::try_from(id % 256).unwrap()]),
        },
        draw: GroupDraw {
            material: 0,
            mesh: 0,
            level: 0,
            indices: 0..3,
            winding: Winding::Ordinary,
        },
    }
}

#[test]
fn frame_source_changes_with_camera_and_poses_and_keeps_the_last_good_frame_on_failure() {
    let source = Arc::new(ChangingSource {
        calls: AtomicUsize::new(0),
        fail: AtomicBool::new(false),
        empty: AtomicBool::new(false),
    });
    let deferred = Deferred::with_slot(
        DeferredRoute::new(vec![("colour", wgpu::TextureFormat::Rgba8Unorm)])
            .with_group_source(source.clone()),
        &DeferredSlot::default(),
    );
    let first_poses = TestPoses { start: 3 };
    let first = deferred
        .select_groups(&test_frame(0), &first_poses)
        .unwrap()
        .unwrap();
    deferred.publish_selected_frame(first.clone());
    let first = deferred.selected_frame().unwrap();

    let changed_poses = TestPoses { start: 7 };
    let changed = deferred
        .select_groups(&test_frame(1), &changed_poses)
        .unwrap()
        .unwrap();
    deferred.publish_selected_frame(changed.clone());
    let changed = deferred.selected_frame().unwrap();
    assert_ne!(first.groups[0].id, changed.groups[0].id);
    assert_eq!(changed.constants[0].scene.as_ref(), &[1]);
    assert_eq!(changed.constants[0].frame.as_ref(), &[7]);

    source.fail.store(true, Ordering::Relaxed);
    assert!(
        deferred
            .select_groups(&test_frame(2), &changed_poses)
            .is_err()
    );
    assert!(Arc::ptr_eq(&changed, &deferred.selected_frame().unwrap()));

    source.fail.store(false, Ordering::Relaxed);
    source.empty.store(true, Ordering::Relaxed);
    let empty = deferred
        .select_groups(&test_frame(2), &changed_poses)
        .unwrap()
        .unwrap();
    deferred.publish_selected_frame(empty);
    assert!(deferred.selected_frame().unwrap().groups.is_empty());
    assert_eq!(
        changed.groups.len(),
        1,
        "a held frame keeps its selected list"
    );

    let replacement = Deferred::with_slot(
        DeferredRoute::new(vec![("colour", wgpu::TextureFormat::Rgba8Unorm)])
            .with_group_source(source),
        &DeferredSlot::default(),
    );
    assert!(replacement.selected_frame().is_none());
}
pub(super) struct TestPoses {
    pub(super) start: u32,
}

impl DeclaredPoseLookup for TestPoses {
    fn current_start(&self, handle: SkinPoseHandle) -> Option<u32> {
        (handle.raw() == 0).then_some(self.start)
    }
}

pub(super) fn test_frame(camera_x: i64) -> crate::frame::FrameUniform {
    let view = crate::view::SceneView::new(
        crate::view::CameraPose {
            eye_millimeters: [camera_x * 1_000, -1_000, 0],
            target_millimeters: [camera_x * 1_000, 0, 0],
        },
        worldrunner_render_plan::SceneCamera {
            vertical_fov_millidegrees: 90_000,
            near_plane_millimeters: 100,
            far_plane_millimeters: 100_000,
        },
        crate::view::Viewport {
            width: 100,
            height: 100,
        },
    )
    .unwrap();
    crate::frame::FrameUniform::unlit(&view)
}
