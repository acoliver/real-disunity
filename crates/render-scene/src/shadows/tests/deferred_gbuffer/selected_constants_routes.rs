//! Constants and groups are selected and staged once a frame, with the depth of the route's own
//! prepass or the frame's, in whole and in split frames.
use super::selected_constants::{
    BLACK, BLOCK, ConstantsSource, colours, constants, constants_programs, halves, plain_group,
    two_choices,
};
use super::selected_records::{prepass_renderer, prepass_scene, prepass_scheduler};
use super::uniform_groups::{GREEN, RED, SEMANTIC, YELLOW, program};
use super::*;
use crate::draw::{DeclaredFrame, DeclaredFrameSource, DeclaredFrameView};
use crate::object::{GameImportSource, GameMaterialImports, GroupData, InstanceGroup};
use std::collections::BTreeSet;
use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering};
use worldrunner_render_plan::{SceneAffineMatrix, SceneSkeleton, SceneSkinPose, SkinPoseHandle};
use worldrunner_render_program::binding::{
    BindingAddress, BindingSource, EngineSemantic, ResourceBinding, ResourceKind, StorageAccess,
};

/// A scene with a depth prepass, drawn through one scheduler in whole or in split frames.
pub(super) struct Routed {
    context: GpuContext,
    scheduler: crate::compositor::FrameRenderer,
    pub(super) renderer: ShadowedScene,
}

impl Routed {
    fn new(source: Arc<dyn DeclaredFrameSource>, shared_depth: bool) -> Self {
        Self::with_programs(source, shared_depth, &constants_programs())
    }

    pub(super) fn with_programs(
        source: Arc<dyn DeclaredFrameSource>,
        shared_depth: bool,
        programs: &GameMaterialPrograms,
    ) -> Self {
        let context = context();
        let scene = prepass_scene();
        let mut renderer = prepass_renderer(&context, &scene, programs);
        let mut route = route().with_group_source(source);
        if shared_depth {
            route = route.with_frame_depth();
        }
        renderer.scene_mut().set_deferred_route(Some(route));
        let scheduler = prepass_scheduler(&context, &scene, renderer.scene_mut());
        Self {
            context,
            scheduler,
            renderer,
        }
    }

    /// Splits every later frame into a depth prefix and the rest, or draws it whole.
    pub(super) fn split(&mut self, split: bool) {
        let settings = split.then(|| SdsmSettings {
            policy: AdoptionPolicy::SameFrameCapture,
            range: super::super::sdsm::policy(),
        });
        self.renderer
            .set_depth_fitting(&self.context, settings)
            .unwrap();
    }

    fn encode(&mut self, view: &SceneView, submit: bool) {
        let (color, depth) =
            crate::offscreen::scheduler::scene_attachments(&self.scheduler).unwrap();
        let attachments = crate::compositor::ColorDepth {
            color: &color,
            depth: &depth,
        };
        if self.renderer.depth_fitting.is_some() {
            assert!(submit, "a split frame submits its prefix");
            let host = HostFrame {
                source_frame: None,
                same_frame_capture: true,
                terms: &[],
            };
            let _ = crate::compositor::plan_trace::take();
            self.renderer
                .render_depth_fitted_host(
                    &self.context,
                    view,
                    attachments,
                    host,
                    &mut self.scheduler,
                )
                .unwrap();
            let plans = crate::compositor::plan_trace::take();
            assert!(plans.iter().any(|plan| plan.prefix), "the frame is split");
            return;
        }
        let prepared = self
            .context
            .submission()
            .prepare(self.context.device(), |encoder, _| {
                self.renderer.encode_with(
                    &self.context,
                    view,
                    attachments,
                    encoder,
                    &mut self.scheduler,
                )
            })
            .map_err(worldrunner_render_gpu::submission::PrepareError::into_error)
            .unwrap();
        if submit {
            prepared.submit().unwrap().index().unwrap();
        } else {
            drop(prepared);
        }
    }

    pub(super) fn draw(&mut self, view: &SceneView) -> [BTreeSet<[u8; 4]>; 2] {
        self.encode(view, true);
        let texture = self.renderer.scene_mut().gbuffer_texture(0).unwrap();
        halves(
            read_rgba8(&self.context, &texture),
            texture.width() as usize,
        )
    }

    /// The bytes one frame uploads through staging.
    fn uploaded(&mut self) -> u64 {
        let before = self.context.submission().upload_staging().uploaded_bytes;
        self.encode(&view(), true);
        self.context.submission().upload_staging().uploaded_bytes - before
    }
}

/// Shared or independent depth, in whole or in split frames.
pub(super) const ROUTES: [(bool, bool); 4] =
    [(false, false), (false, true), (true, false), (true, true)];

fn red_and_green() -> DeclaredFrame {
    two_choices(vec![constants(0, 1.0, 0.0), constants(1, 0.0, 1.0)])
}

#[test]
fn every_route_selects_once_and_draws_its_constants_on_the_first_frame() {
    let _session = crate::test_support::SceneTestSession::acquire();
    for (shared, split) in ROUTES {
        let source = ConstantsSource::new(red_and_green());
        let mut routed = Routed::new(source.clone(), shared);
        routed.split(split);
        let drawn = routed.draw(&view());
        assert_eq!(drawn, colours(RED, GREEN), "shared {shared}, split {split}");
        assert_eq!(source.selects(), 1, "shared {shared}, split {split}");
    }
}

#[test]
fn every_route_uploads_a_changed_block_once() {
    let _session = crate::test_support::SceneTestSession::acquire();
    for (shared, split) in ROUTES {
        let source = ConstantsSource::new(red_and_green());
        let mut routed = Routed::new(source.clone(), shared);
        routed.split(split);
        for _ in 0..3 {
            routed.draw(&view());
        }
        let unchanged = routed.uploaded();
        source.frame.lock().constants[1] = constants(1, 1.0, 1.0);
        let changed = routed.uploaded();
        assert_eq!(
            changed,
            unchanged + u64::from(BLOCK),
            "shared {shared}, split {split}"
        );
        assert_eq!(routed.draw(&view()), colours(RED, YELLOW));
    }
}

/// The upload of a split frame after a cancelled whole frame, which had other constants when
/// `changed`. The split frame has the constants of the frames before both.
fn split_upload_after_a_cancelled_frame(changed: bool) -> u64 {
    let source = ConstantsSource::new(red_and_green());
    let mut routed = Routed::new(source.clone(), false);
    for _ in 0..3 {
        routed.draw(&view());
    }
    if changed {
        source.frame.lock().constants[1] = constants(1, 1.0, 1.0);
    }
    // Stop after selection. Encoding the whole frame would consume the pending blocks.
    let camera = crate::frame::FrameUniform::new(&view(), None).unwrap();
    let selected = source.selects();
    let pending = routed
        .context
        .submission()
        .prepare(routed.context.device(), |_, _| {
            routed.renderer.scene_mut().select_declared_frame(&camera)
        })
        .unwrap();
    assert_eq!(source.selects(), selected + 1);
    drop(pending);
    source.set(red_and_green());
    routed.split(true);
    let uploaded = routed.uploaded();
    assert_eq!(routed.draw(&view()), colours(RED, GREEN));
    uploaded
}

#[test]
fn an_independent_depth_prefix_does_not_upload_the_constants_of_an_earlier_selection() {
    let _session = crate::test_support::SceneTestSession::acquire();
    assert_eq!(
        split_upload_after_a_cancelled_frame(true),
        split_upload_after_a_cancelled_frame(false)
    );
}

/// Red constants while the camera is left of the origin or on it, green ones to its right.
struct CameraSource;

impl DeclaredFrameSource for CameraSource {
    fn select(
        &self,
        view: &DeclaredFrameView<'_>,
    ) -> Result<DeclaredFrame, worldrunner_render_post::FrameError> {
        let right = view.camera.camera_position_millimeters[0] > 0;
        let (red, green) = if right { (0.0, 1.0) } else { (1.0, 0.0) };
        Ok(two_choices(vec![
            constants(0, red, green),
            constants(1, 0.0, 0.0),
        ]))
    }
}

#[test]
fn a_moved_camera_changes_the_constants_of_the_same_frame() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let moved = SceneView::new(
        crate::view::CameraPose {
            eye_millimeters: [500, -4_000, 6_500],
            target_millimeters: [500, 0, 0],
        },
        *super::super::fixture::effects(600_000).camera(),
        view().viewport(),
    )
    .unwrap();
    for (shared, split) in ROUTES {
        let mut routed = Routed::new(Arc::new(CameraSource), shared);
        routed.split(split);
        for (view, left) in [(view(), RED), (moved, GREEN), (view(), RED)] {
            let drawn = routed.draw(&view);
            assert_eq!(
                drawn,
                colours(left, BLACK),
                "shared {shared}, split {split}"
            );
        }
    }
}

/// Draws one red group with the palette start of the pose it names.
struct PoseSource(AtomicU32);

impl DeclaredFrameSource for PoseSource {
    fn select(
        &self,
        view: &DeclaredFrameView<'_>,
    ) -> Result<DeclaredFrame, worldrunner_render_post::FrameError> {
        let pose = SkinPoseHandle::from_raw(self.0.load(Ordering::Relaxed));
        let start = view.poses.current_start(pose).expect("a resident pose");
        Ok(DeclaredFrame {
            groups: vec![posed_group(start)],
            constants: Vec::new(),
        })
    }
}

/// The pose start takes the padding between the offset and the colour of the group block.
fn posed_group(start: u32) -> InstanceGroup {
    let mut group = plain_group(701, 0, 0.0);
    group.bounds = [glam::Vec3::splat(-2.0), glam::Vec3::splat(2.0)];
    let GroupData::Uniform { prefix, .. } = &mut group.data else {
        unreachable!("plain groups are uniform groups");
    };
    let mut bytes = prefix.to_vec();
    bytes[8..12].copy_from_slice(&start.to_le_bytes());
    bytes[16..20].copy_from_slice(&1.0_f32.to_le_bytes());
    *prefix = bytes.into();
    group
}

/// Moves the quad by the first joint of the group's pose.
fn posed_programs() -> GameMaterialPrograms {
    let palette = EngineSemantic::named("test.skin_palette");
    let mut imports = GameMaterialImports::default();
    imports.insert(palette.clone(), GameImportSource::ResidentSkinPalette);
    let mut value = program(0).with_imports(1, imports);
    value.material_layout = worldrunner_render_program::binding::ResourceLayout::new(vec![
        ResourceBinding {
            at: BindingAddress { set: 1, binding: 0 },
            source: BindingSource::Engine(EngineSemantic::named(SEMANTIC)),
            visibility: wgpu::ShaderStages::VERTEX | wgpu::ShaderStages::FRAGMENT,
            kind: ResourceKind::Uniform { min_size: 32 },
        },
        ResourceBinding {
            at: BindingAddress { set: 1, binding: 1 },
            source: BindingSource::Engine(palette),
            visibility: wgpu::ShaderStages::VERTEX,
            kind: ResourceKind::Storage {
                access: StorageAccess::ReadOnly,
                min_size: 0,
            },
        },
    ]);
    value.stages.vertex.source = StageSource::Wgsl(Arc::from(
        "struct Group { offset: vec2<f32>, pose: u32, colour: vec4<f32>, }; @group(1) @binding(0) var<uniform> selected: Group; @group(1) @binding(1) var<storage, read> palette: array<vec4<f32>>; @vertex fn vs_selected(@location(0) position: vec3<f32>) -> @builtin(position) vec4<f32> { let shift = palette[selected.pose * 3u].w; return vec4<f32>(position.x + shift, position.y, position.z, 1.0); }",
    ));
    let mut programs = GameMaterialPrograms::default();
    programs.register(value);
    programs
}

/// The scene of the uniform-group tests with two one-joint poses, moved left and right.
fn posed_scene() -> RenderScene {
    let source = super::declared_casters::declared_scene_without_declared_placements();
    let pose = |shift| {
        let current = vec![SceneAffineMatrix {
            translation_millimeters: [shift, 0, 0],
            ..SceneAffineMatrix::IDENTITY
        }];
        SceneSkinPose::new(current, vec![SceneAffineMatrix::IDENTITY]).unwrap()
    };
    let geometry = SceneGeometry::new_with_skinning_resources(
        source.geometry().meshes().to_vec(),
        source.geometry().objects().to_vec(),
        vec![SceneSkeleton::new(vec![None], vec![SceneAffineMatrix::IDENTITY]).unwrap()],
        vec![pose(-450), pose(450)],
    )
    .and_then(|geometry| {
        geometry.with_declared_formats(source.geometry().declared_formats().to_vec())
    })
    .unwrap();
    RenderScene::new(SceneParts {
        resources: source.resources().clone(),
        geometry,
        terrain: None,
        effects: source.effects().cloned(),
    })
    .unwrap()
}

#[test]
fn a_group_draws_with_the_pose_start_selected_for_its_frame() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = context();
    let source = Arc::new(PoseSource(AtomicU32::new(0)));
    let mut renderer = shadowed(&context, &posed_scene(), settings()).unwrap();
    renderer
        .scene_mut()
        .set_game_material_programs(&posed_programs())
        .unwrap();
    renderer
        .scene_mut()
        .set_deferred_route(Some(route().with_group_source(source.clone())));
    let left = [[RED].into(), BTreeSet::new()];
    let right = [BTreeSet::new(), [RED].into()];
    for (pose, expected) in [(0, &left), (1, &right), (0, &left)] {
        source.0.store(pose, Ordering::Relaxed);
        let drawn = super::selected_constants::draw_halves(&mut renderer, &context);
        assert_eq!(
            &drawn, expected,
            "current pose {pose}, previous pose is identity"
        );
    }
}
