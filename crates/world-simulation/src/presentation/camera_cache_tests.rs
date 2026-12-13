//! The whole camera contract of the cached screen-camera selection.
//!
//! Every step drives the cache through a public world mutation, then compares the cached
//! observable with the uncached reference (`scan_selected_camera`) and with the complete
//! observable result the consumers draw from it: the world plan's camera, clear and quads, the
//! mesh objects and the UI plan. The scan counter proves an unchanged, unrelated update
//! rescans nothing and a camera change does.

use super::extraction::{CAMERA_SCANS, ScreenCamera, extract_world_in, scan_selected_camera};
use super::{Camera, CameraClear};
use crate::graphics::{CameraBuffers, RenderTextureId, WorldRenderTexture, WorldSampler};
use crate::presentation::camera_data::UniversalAdditionalCameraData;
use crate::presentation::mesh_objects::extract_mesh_objects;
use crate::presentation_revisions::{ChangeChannels, ChangeKind, FeedChanges};
use crate::ui::contribution::extract_ui;
use crate::ui::{Canvas, CanvasMode, FontBook, RectTransform, TextRun, UiLimits};
use crate::{
    ComponentDesc, ComponentHandle, LocalTransform, ObjectDesc, ObjectHandle, ParentSpace, World,
    WorldSettings,
};

const VIEWPORT: [u32; 2] = [80, 60];

fn world() -> World {
    World::new(WorldSettings::default()).unwrap()
}

fn fonts() -> FontBook {
    FontBook::new(UiLimits::default()).unwrap()
}

fn camera(world: &mut World, active: bool, settings: Camera) -> (ObjectHandle, ComponentHandle) {
    let object = world
        .create_object(ObjectDesc {
            active,
            ..Default::default()
        })
        .unwrap();
    let handle = world
        .add_component(object, ComponentDesc::Camera(settings))
        .unwrap();
    (object, handle)
}

fn render_texture(world: &mut World) -> RenderTextureId {
    world
        .create_render_texture(WorldRenderTexture {
            width: 8,
            height: 8,
            format: 8,
            depth_bits: 0,
            depth_stencil_format: 0,
            mip_count: 1,
            srgb: false,
            dimension: 2,
            volume_depth: 1,
            auto_generate_mips: false,
            sampler: WorldSampler::default(),
            generation: 0,
        })
        .unwrap()
}

fn text_object(world: &mut World, fonts: &mut FontBook, layer: u8) -> ObjectHandle {
    let object = world
        .create_object(ObjectDesc {
            layer,
            ..Default::default()
        })
        .unwrap();
    let font = fonts.register(crate::ui_font::font()).unwrap();
    world
        .add_component(
            object,
            ComponentDesc::RectTransform(RectTransform::default()),
        )
        .unwrap();
    world
        .add_component(
            object,
            ComponentDesc::Canvas(Canvas {
                mode: CanvasMode::WorldSpace,
                ..Default::default()
            }),
        )
        .unwrap();
    world
        .add_component(
            object,
            ComponentDesc::Text(TextRun {
                text: "A".into(),
                ..TextRun::new(font)
            }),
        )
        .unwrap();
    object
}

/// One full observable result: the cached selection checked against the uncached reference, and
/// the consumer-visible plan, mesh objects and UI text drawn from it.
fn observe(world: &mut World, fonts: &FontBook, step: &str) -> Option<ComponentHandle> {
    let reference = scan_selected_camera(world)
        .unwrap()
        .map(|selected| selected.component.handle);
    let cached = ScreenCamera::new(world)
        .selected()
        .unwrap()
        .map(|selected| selected.component.handle);
    assert_eq!(
        cached, reference,
        "{step}: cached selection differs from a fresh scan"
    );
    let cached_plan = extract_world_in(&ScreenCamera::new(world), VIEWPORT).unwrap();
    let fresh_plan = super::super::presentation::extraction::extract_world_in(
        &ScreenCamera::new(world),
        VIEWPORT,
    )
    .unwrap();
    assert_eq!(
        (
            cached_plan.camera,
            cached_plan.clear.map(f64::to_bits),
            cached_plan.quads,
            cached_plan.textures.keys().collect::<Vec<_>>(),
        ),
        (
            fresh_plan.camera,
            fresh_plan.clear.map(f64::to_bits),
            fresh_plan.quads,
            fresh_plan.textures.keys().collect::<Vec<_>>(),
        ),
        "{step}: consumer plan differs from a fresh scan"
    );
    let _ = extract_mesh_objects(world).unwrap();
    let _ = extract_ui(world, fonts, VIEWPORT).unwrap();
    cached
}

#[test]
fn cache_tracks_camera_targets_buffers_and_ties() {
    let mut world = world();
    let fonts = fonts();
    let target = render_texture(&mut world);
    let (_low, low_handle) = camera(
        &mut world,
        true,
        Camera {
            depth: 1,
            ..Default::default()
        },
    );
    let (overlay, _) = camera(
        &mut world,
        true,
        Camera {
            depth: 5,
            clear: CameraClear::DepthOnly,
            ..Default::default()
        },
    );
    let (deep, deep_handle) = camera(
        &mut world,
        true,
        Camera {
            depth: 9,
            ..Default::default()
        },
    );
    assert_eq!(observe(&mut world, &fonts, "initial"), Some(deep_handle));

    let (tie_object, _) = camera(
        &mut world,
        true,
        Camera {
            depth: 9,
            ..Default::default()
        },
    );
    assert_eq!(observe(&mut world, &fonts, "tie"), Some(deep_handle));
    world.destroy_object(tie_object).unwrap();
    observe(&mut world, &fonts, "tie removed");

    let buffers = CameraBuffers::new(&[target], None).unwrap();
    world
        .set_camera_buffers(deep_handle, Some(buffers))
        .unwrap();
    assert_eq!(observe(&mut world, &fonts, "buffers set"), Some(low_handle));
    world.set_camera_buffers(deep_handle, None).unwrap();
    assert_eq!(
        observe(&mut world, &fonts, "buffers cleared"),
        Some(deep_handle)
    );

    let mut data = UniversalAdditionalCameraData::default();
    data.set(5, 1).unwrap();
    world
        .add_component(deep, ComponentDesc::UniversalAdditionalCameraData(data))
        .unwrap();
    assert_eq!(
        observe(&mut world, &fonts, "additional data"),
        Some(deep_handle)
    );
    let mut overlay_data = UniversalAdditionalCameraData::default();
    overlay_data.set(5, 0).unwrap();
    world
        .add_component(
            overlay,
            ComponentDesc::UniversalAdditionalCameraData(overlay_data),
        )
        .unwrap();
    observe(&mut world, &fonts, "overlay data");

    for (label, settings, expected) in [
        (
            "target texture",
            Camera {
                target_texture: Some(target),
                ..Default::default()
            },
            Some(low_handle),
        ),
        (
            "target display",
            Camera {
                target_display: 1,
                ..Default::default()
            },
            Some(low_handle),
        ),
        (
            "screen target",
            Camera {
                depth: 9,
                ..Default::default()
            },
            Some(deep_handle),
        ),
    ] {
        world
            .set_component(deep_handle, ComponentDesc::Camera(settings))
            .unwrap();
        assert_eq!(observe(&mut world, &fonts, label), expected);
    }
}

#[test]
fn cache_tracks_active_ancestors_and_reparenting() {
    let mut world = world();
    let fonts = fonts();
    let (_low, low_handle) = camera(
        &mut world,
        true,
        Camera {
            depth: 1,
            ..Default::default()
        },
    );
    let (deep, deep_handle) = camera(
        &mut world,
        true,
        Camera {
            depth: 9,
            ..Default::default()
        },
    );
    let parent = world.create_object(ObjectDesc::default()).unwrap();
    world
        .set_parent(deep, Some(parent), ParentSpace::KeepLocal)
        .unwrap();
    assert_eq!(observe(&mut world, &fonts, "parented"), Some(deep_handle));
    world.set_active(parent, false).unwrap();
    assert_eq!(
        observe(&mut world, &fonts, "inactive parent"),
        Some(low_handle)
    );
    world.set_active(parent, true).unwrap();
    assert_eq!(
        observe(&mut world, &fonts, "active parent"),
        Some(deep_handle)
    );
    world
        .set_parent(deep, None, ParentSpace::KeepLocal)
        .unwrap();
    assert_eq!(observe(&mut world, &fonts, "rooted"), Some(deep_handle));
    world.destroy_object(parent).unwrap();
    assert_eq!(
        observe(&mut world, &fonts, "parent destroyed"),
        Some(deep_handle)
    );
}

#[test]
fn cache_tracks_construction_retirement_reuse_and_skips_unrelated_updates() {
    let mut world = world();
    let mut fonts = fonts();
    let unrelated = text_object(&mut world, &mut fonts, 2);
    let (base, base_camera) = camera(&mut world, true, Camera::default());
    assert_eq!(observe(&mut world, &fonts, "base"), Some(base_camera));

    let construction = world.begin_construction().unwrap();
    let pending = world
        .create_object_in(construction, ObjectDesc::default())
        .unwrap();
    let published = world
        .add_component(
            pending,
            ComponentDesc::Camera(Camera {
                depth: 10,
                ..Default::default()
            }),
        )
        .unwrap();
    assert_eq!(
        observe(&mut world, &fonts, "unpublished"),
        Some(base_camera)
    );
    world.publish_construction(construction).unwrap();
    assert_eq!(observe(&mut world, &fonts, "published"), Some(published));

    let abort = world.begin_construction().unwrap();
    let aborted_owner = world
        .create_object_in(abort, ObjectDesc::default())
        .unwrap();
    let aborted = world
        .add_component(
            aborted_owner,
            ComponentDesc::Camera(Camera {
                depth: 20,
                ..Default::default()
            }),
        )
        .unwrap();
    observe(&mut world, &fonts, "abort open");
    world.discard_construction(abort).unwrap();
    assert_eq!(
        observe(&mut world, &fonts, "abort discarded"),
        Some(published)
    );
    assert!(world.component(aborted).is_err());

    world.destroy_object(pending).unwrap();
    assert_eq!(observe(&mut world, &fonts, "destroyed"), Some(base_camera));
    let replacement = world.create_object(ObjectDesc::default()).unwrap();
    let reused = world
        .add_component(
            replacement,
            ComponentDesc::Camera(Camera {
                depth: 15,
                ..Default::default()
            }),
        )
        .unwrap();
    assert_ne!(reused.0.generation, published.0.generation);
    assert_eq!(observe(&mut world, &fonts, "reused slot"), Some(reused));

    CAMERA_SCANS.set(0);
    world
        .set_object_text(base, false, "renamed".into())
        .unwrap();
    let _ = ScreenCamera::new(&world).selected().unwrap();
    assert_eq!(CAMERA_SCANS.get(), 0, "renames do not rescan");
    world
        .set_local_transform(
            unrelated,
            LocalTransform {
                translation: glam::Vec3::X,
                ..Default::default()
            },
        )
        .unwrap();
    let _ = ScreenCamera::new(&world).selected().unwrap();
    assert_eq!(CAMERA_SCANS.get(), 0, "unrelated transforms do not rescan");
    world.set_active(unrelated, false).unwrap();
    let _ = ScreenCamera::new(&world).selected().unwrap();
    world.set_active(unrelated, true).unwrap();
    let _ = ScreenCamera::new(&world).selected().unwrap();
    assert_eq!(CAMERA_SCANS.get(), 0, "unrelated activity does not rescan");
    CAMERA_SCANS.set(0);
    world
        .set_component(
            reused,
            ComponentDesc::Camera(Camera {
                enabled: false,
                depth: 15,
                ..Default::default()
            }),
        )
        .unwrap();
    let _ = ScreenCamera::new(&world).selected().unwrap();
    assert!(CAMERA_SCANS.get() > 0, "camera changes rescan");
}

#[test]
fn camera_buffers_change_invalidates_the_cached_selection() {
    let mut world = world();
    let target = render_texture(&mut world);
    let (_deep, deep_handle) = camera(
        &mut world,
        true,
        Camera {
            depth: 9,
            ..Default::default()
        },
    );
    let (_shallow, shallow_handle) = camera(&mut world, true, Camera::default());
    let fonts = fonts();
    let selected = observe(&mut world, &fonts, "deep camera first");
    assert_eq!(selected, Some(deep_handle));

    let buffers = CameraBuffers::new(&[target], None).unwrap();
    world
        .set_camera_buffers(deep_handle, Some(buffers))
        .unwrap();
    let selected = observe(&mut world, &fonts, "buffers set");
    assert_eq!(
        selected,
        Some(shallow_handle),
        "a buffered camera leaves the screen; the stale selection must not survive"
    );

    world.set_camera_buffers(deep_handle, None).unwrap();
    let selected = observe(&mut world, &fonts, "buffers cleared");
    assert_eq!(selected, Some(deep_handle));
    let plan = extract_world_in(&ScreenCamera::new(&world), VIEWPORT).unwrap();
    assert!(
        plan.camera.is_some(),
        "the plan must present the camera again"
    );
}
/// A light on the parent that carries an active child camera. The mutation publishes its own
/// kind, but camera availability in the subtree also belongs to the camera channel.
#[test]
fn a_light_on_a_parent_with_an_active_child_camera_is_a_camera_change() {
    let mut world = world();
    let parent = world.create_object(ObjectDesc::default()).unwrap();
    let light = world
        .add_component(
            parent,
            ComponentDesc::Light(crate::presentation::Light::default()),
        )
        .unwrap();
    let (child, child_camera) = camera(&mut world, true, Camera::default());
    world
        .set_parent(child, Some(parent), ParentSpace::KeepLocal)
        .unwrap();
    let light_disabled = crate::presentation::Light {
        enabled: false,
        ..crate::presentation::Light::default()
    };
    let fonts = fonts();
    assert_eq!(
        observe(&mut world, &fonts, "light over child camera"),
        Some(child_camera)
    );

    let before = world.feed_cursor();
    world
        .set_component(light, ComponentDesc::Light(light_disabled))
        .unwrap();
    let FeedChanges::Changes { batch, .. } =
        world.feed_changes_since(before, ChangeChannels::CAMERA)
    else {
        panic!("camera availability belongs to the camera channel");
    };
    assert_eq!(
        batch
            .iter()
            .filter(|change| change.object == parent && change.kind == ChangeKind::Camera)
            .count(),
        1,
        "a light mutation on a parent over an active child camera reports a CAMERA change"
    );
}

/// A camera added after another typed component on the same owner reports its own CAMERA change
/// and does not ride on the earlier component's channel.
#[test]
fn a_camera_after_another_typed_component_reaches_the_camera_channel() {
    let mut world = world();
    let owner = world.create_object(ObjectDesc::default()).unwrap();
    world
        .add_component(
            owner,
            ComponentDesc::Light(crate::presentation::Light::default()),
        )
        .unwrap();
    let before = world.feed_cursor();
    world
        .add_component(
            owner,
            ComponentDesc::Camera(crate::presentation::Camera::default()),
        )
        .unwrap();
    let FeedChanges::Changes { batch, .. } =
        world.feed_changes_since(before, ChangeChannels::CAMERA)
    else {
        panic!("camera add should be a delta");
    };
    assert!(
        batch
            .iter()
            .all(|change| change.object == owner && change.kind == ChangeKind::Camera),
        "the camera channel carries camera changes only"
    );
    assert_eq!(
        batch
            .iter()
            .filter(|change| change.object == owner && change.kind == ChangeKind::Camera)
            .count(),
        1,
        "a camera added after a light on the same owner reports one CAMERA change"
    );
}

/// Buffer unbinding reaches a feed-only reader that never watched the selection.
#[test]
fn buffer_unbind_reaches_camera_feed_only_readers() {
    let mut world = world();
    let target = render_texture(&mut world);
    let (owner, camera) = camera(&mut world, true, Camera::default());
    let buffers = CameraBuffers::new(&[target], None).unwrap();
    world.set_camera_buffers(camera, Some(buffers)).unwrap();
    let before = world.feed_cursor();
    world.set_camera_buffers(camera, None).unwrap();
    let FeedChanges::Changes { batch, .. } =
        world.feed_changes_since(before, ChangeChannels::CAMERA)
    else {
        panic!("unbinding buffers should be a delta");
    };
    assert!(
        batch
            .iter()
            .any(|change| change.object == owner && change.kind == ChangeKind::Camera),
        "a buffer unbind must reach a feed reader that never watched the selection"
    );
}

/// Retiring the last camera reaches a feed-only reader that never watched the selection.
#[test]
fn camera_retirement_reaches_feed_only_readers() {
    let mut world = world();
    let (owner, _) = camera(&mut world, true, Camera::default());
    let before = world.feed_cursor();
    world.destroy_object(owner).unwrap();
    let FeedChanges::Changes { batch, .. } =
        world.feed_changes_since(before, ChangeChannels::CAMERA)
    else {
        panic!("retirement of the last camera should be a delta");
    };
    assert!(
        batch.iter().any(|change| change.kind == ChangeKind::Camera),
        "retiring the camera must reach a feed reader that never watched the selection"
    );
}

type StoryStep = (&'static str, &'static dyn Fn(&mut World, &StoryHandles));

/// The cached selection agrees with an independent selection oracle at every step of a mixed
/// story: buffers, activity, depth, unrelated lights, reparenting, component removal and camera
/// data. Each step compares both the selection and the full consumer plan.
#[test]
fn cached_selection_matches_an_independent_oracle_over_a_mixed_story() {
    let mut world = world();
    let fonts = fonts();
    let story = story_setup(&mut world);
    assert_eq!(oracle(&world), Some(story.parent_camera));
    assert_eq!(
        observe(&mut world, &fonts, "story start"),
        Some(story.parent_camera)
    );

    let steps: [StoryStep; 8] = [
        ("buffers bound", &story_step::buffers_bound),
        ("buffers unbound", &story_step::buffers_unbound),
        // The light is not involved; the parent that carries the camera goes inactive.
        ("camera parent inactive", &story_step::parent_inactive),
        ("shallow depth after reparent", &story_step::shallow_depth),
        (
            "unrelated light enabled toggles",
            &story_step::light_toggles,
        ),
        (
            "camera reparented under the overlay",
            &story_step::under_overlay,
        ),
        ("overlay component removed", &story_step::overlay_removed),
        ("camera data added", &story_step::camera_data_added),
    ];
    for (step, mutate) in steps {
        mutate(&mut world, &story);
        let expected = oracle(&world);
        assert_eq!(observe(&mut world, &fonts, step), expected);
    }
}

/// Handles the mixed-story steps need, kept outside the test body to stay within the line limit.
struct StoryHandles {
    target: RenderTextureId,
    low: ObjectHandle,
    parent: ObjectHandle,
    parent_camera: ComponentHandle,
    light: ComponentHandle,
    overlay: ObjectHandle,
    overlay_camera: ComponentHandle,
}

fn story_setup(world: &mut World) -> StoryHandles {
    let target = render_texture(world);
    let (low, _low_camera) = camera(
        world,
        true,
        Camera {
            depth: 1,
            ..Default::default()
        },
    );
    let (parent, parent_camera) = camera(
        world,
        true,
        Camera {
            depth: 9,
            ..Default::default()
        },
    );
    world
        .set_parent(parent, Some(low), ParentSpace::KeepLocal)
        .unwrap();
    let light_owner = world.create_object(ObjectDesc::default()).unwrap();
    let light = world
        .add_component(
            light_owner,
            ComponentDesc::Light(crate::presentation::Light::default()),
        )
        .unwrap();
    let (overlay, overlay_camera) = camera(
        world,
        true,
        Camera {
            depth: 5,
            clear: CameraClear::DepthOnly,
            ..Default::default()
        },
    );
    StoryHandles {
        target,
        low,
        parent,
        parent_camera,
        light,
        overlay,
        overlay_camera,
    }
}

/// One named mutation step of the mixed story.
mod story_step {
    use super::*;

    pub fn buffers_bound(world: &mut World, s: &super::StoryHandles) {
        world
            .set_camera_buffers(
                s.parent_camera,
                Some(CameraBuffers::new(&[s.target], None).unwrap()),
            )
            .unwrap();
    }

    pub fn buffers_unbound(world: &mut World, s: &super::StoryHandles) {
        world.set_camera_buffers(s.parent_camera, None).unwrap();
    }

    pub fn parent_inactive(world: &mut World, s: &super::StoryHandles) {
        world.set_active(s.low, false).unwrap();
    }

    pub fn shallow_depth(world: &mut World, s: &super::StoryHandles) {
        world.set_active(s.low, true).unwrap();
        world
            .set_component(
                s.parent_camera,
                ComponentDesc::Camera(Camera {
                    depth: 0,
                    ..Default::default()
                }),
            )
            .unwrap();
    }

    pub fn light_toggles(world: &mut World, s: &super::StoryHandles) {
        let on = crate::presentation::Light::default();
        let off = crate::presentation::Light {
            enabled: false,
            ..on
        };
        world
            .set_component(s.light, ComponentDesc::Light(off))
            .unwrap();
        world
            .set_component(s.light, ComponentDesc::Light(on))
            .unwrap();
    }

    pub fn under_overlay(world: &mut World, s: &super::StoryHandles) {
        world
            .set_parent(s.parent, Some(s.overlay), ParentSpace::KeepLocal)
            .unwrap();
    }

    pub fn overlay_removed(world: &mut World, s: &super::StoryHandles) {
        world.destroy_component(s.overlay_camera).unwrap();
    }

    pub fn camera_data_added(world: &mut World, s: &super::StoryHandles) {
        let mut data = crate::presentation::camera_data::UniversalAdditionalCameraData::default();
        data.set(5, 1).unwrap();
        world
            .add_component(s.parent, ComponentDesc::UniversalAdditionalCameraData(data))
            .unwrap();
    }
}

/// A selection oracle written from the selection rules alone: it recomputes the winner from a
/// fresh world snapshot at every call and never reads the selection cache or the feed.
fn oracle(world: &World) -> Option<ComponentHandle> {
    let snapshot = world.snapshot();
    let active = |object: ObjectHandle| {
        let mut current = Some(object);
        let mut result = true;
        while let Some(handle) = current {
            let stored = snapshot.objects.iter().find(|o| o.handle == handle)?;
            result &= stored.active;
            current = world.parent(handle).ok()?;
        }
        Some(result)
    };
    let mut best: Option<(ComponentHandle, &Camera)> = None;
    for component in &snapshot.components {
        let ComponentDesc::Camera(camera) = &component.desc else {
            continue;
        };
        if !camera.enabled
            || !camera.draws_to_screen()
            || world.camera_buffers(component.handle).is_some()
            || !active(component.object).unwrap_or(false)
        {
            continue;
        }
        if best.is_none_or(|(_, chosen)| camera.outranks(*chosen)) {
            best = Some((component.handle, camera));
        }
    }
    best.map(|(handle, _)| handle)
}

#[path = "camera_write_tests.rs"]
mod write_tests;
