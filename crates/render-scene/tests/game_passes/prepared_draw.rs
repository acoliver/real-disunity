//! GPU checks for prepared game feature refusal and frame-owned external groups.
use super::common::FixedPassSourceExt;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use worldrunner_render_post::{
    FrameError, FrameFeature, FrameState, GameFeatureId, GamePassId, PassEntry, PassSlot,
    PrepareContext,
};
use worldrunner_render_program::binding::{
    BindingAddress, BindingSource, EngineSemantic, ResourceBinding, ResourceKind, ResourceLayout,
};
use worldrunner_render_program::module::{
    StageDeclarations, StageKind, StageModule, StageProgram, StageSource,
};
use worldrunner_render_program::runtime::Import;
use worldrunner_render_program::state::RasterState;
use worldrunner_render_scene::compositor::{
    ColorOutput, DepthAccess, GameBuild, GameDraw, GameFeatureFactory, GamePassSpec, GamePasses,
    IndexDeclaration, IndexedGeometry, PassTarget, VertexInputDeclaration,
};

const FEATURE: GameFeatureId = GameFeatureId::new("prepared-draw");

const fn game_id(pass: &'static str, index: u32) -> GamePassId {
    GamePassId {
        feature: FEATURE,
        pass,
        index,
    }
}

/// One frame-covering triangle in declared vertex and index buffers.
fn triangle_geometry(build: &GameBuild<'_>) -> Result<IndexedGeometry, FrameError> {
    let vertices = [-1.0_f32, -1.0, 3.0, -1.0, -1.0, 3.0]
        .into_iter()
        .flat_map(f32::to_le_bytes)
        .collect::<Vec<_>>();
    let indices = [0_u16, 1, 2]
        .into_iter()
        .flat_map(u16::to_le_bytes)
        .collect::<Vec<_>>();
    let vertex_buffer = build.resources.declare_buffer(
        &worldrunner_render_scene::compositor::GameBufferDeclaration {
            label: "indexed vertices",
            usage: worldrunner_render_scene::compositor::GameBufferUsage::Vertex,
            contents: &vertices,
        },
    )?;
    let index_buffer = build.resources.declare_buffer(
        &worldrunner_render_scene::compositor::GameBufferDeclaration {
            label: "indexed indices",
            usage: worldrunner_render_scene::compositor::GameBufferUsage::Index,
            contents: &indices,
        },
    )?;
    Ok(IndexedGeometry {
        vertices: vec![VertexInputDeclaration {
            buffer: vertex_buffer,
            stride: 8,
            step: wgpu::VertexStepMode::Vertex,
            attributes: vec![wgpu::VertexAttribute {
                format: wgpu::VertexFormat::Float32x2,
                offset: 0,
                shader_location: 0,
            }],
        }],
        indices: IndexDeclaration {
            buffer: index_buffer,
            format: wgpu::IndexFormat::Uint16,
            range: 0..3,
        },
        instances: 0..1,
    })
}

struct IndexedGame;

impl GameFeatureFactory for IndexedGame {
    fn name(&self) -> &'static str {
        "indexed public draw"
    }

    fn build(&self, build: &GameBuild<'_>) -> Result<Box<dyn FrameFeature>, FrameError> {
        let geometry = triangle_geometry(build)?;
        let (program, layout) = color_program(&build.resources)?;
        let color = [0.0_f32, 1.0, 0.0, 1.0]
            .into_iter()
            .flat_map(f32::to_le_bytes)
            .collect::<Vec<_>>();
        let color_buffer =
            build
                .resources
                .declare_uniforms("indexed color", &[16], Some(&[&color]))?[0];
        let resources = build.resources.clone();
        let mut draw = GameDraw::indexed(
            "indexed public draw",
            build.resources.clone(),
            program,
            geometry,
            layout,
            Vec::new(),
        )?;
        let spec = GamePassSpec::new(game_id("prepared-draw-final-composite", 0))
            .at(FrameState::Final)
            .writing([ColorOutput::Frame]);
        Ok(
            build.fixed_game_pass_source(vec![spec], move |context: &mut PrepareContext<'_>| {
                let import = resources
                    .import_buffer(EngineSemantic::named("frame color"), color_buffer)
                    .map_err(|error| FrameError::FeaturePreparation {
                        feature: "indexed public draw",
                        reason: error.to_string(),
                    })?;
                let entry =
                    PassEntry::new(PassSlot::Game(game_id("prepared-draw-final-composite", 0)));
                let state = PassTarget::of(context, entry)?.render_state(RasterState {
                    cull: None,
                    front_face: wgpu::FrontFace::Ccw,
                    alpha_to_coverage: false,
                });
                draw.prepare(context, entry, &state, &[import])
                    .map(|ready| vec![ready])
            }),
        )
    }
}

#[test]
fn public_indexed_draw_renders_its_declared_geometry() {
    let _session = worldrunner_render_scene::test_support::SceneTestSession::acquire();
    let scene = super::fixture::quad_scene();
    let mut rig = super::fixture::Rig::new(&scene, super::fixture::SIZE, |settings| {
        settings.game_passes = GamePasses::new().with(Arc::new(IndexedGame));
    });
    let pixels = rig.render().unwrap();
    let center = pixels[(super::fixture::SIZE[1] / 2 * super::fixture::SIZE[0]
        + super::fixture::SIZE[0] / 2) as usize];
    assert!(
        center[1] > 240 && center[0] < 10 && center[2] < 10,
        "{center:?}"
    );
}

use worldrunner_render_scene::wgpu;

struct PreparationFailure;

impl GameFeatureFactory for PreparationFailure {
    fn name(&self) -> &'static str {
        "prepared draw failure"
    }

    fn build(&self, build: &GameBuild<'_>) -> Result<Box<dyn FrameFeature>, FrameError> {
        let spec = GamePassSpec::new(game_id("prepared-draw-final-composite", 0))
            .at(FrameState::Final)
            .writing([ColorOutput::Frame]);
        Ok(
            build.fixed_game_pass_source(vec![spec], |_context: &mut PrepareContext<'_>| {
                Err(FrameError::FeaturePreparation {
                    feature: "prepared draw failure",
                    reason: "synthetic preparation refusal".to_owned(),
                })
            }),
        )
    }
}

struct ColorGame {
    next_group: Arc<AtomicUsize>,
    resources: Arc<std::sync::Mutex<Option<worldrunner_render_scene::compositor::GameResources>>>,
}

impl GameFeatureFactory for ColorGame {
    fn name(&self) -> &'static str {
        "prepared external color"
    }

    fn build(&self, build: &GameBuild<'_>) -> Result<Box<dyn FrameFeature>, FrameError> {
        let (program, external) = color_program(&build.resources)?;
        let initial = [1.0_f32, 0.0, 0.0, 1.0]
            .into_iter()
            .flat_map(f32::to_le_bytes)
            .collect::<Vec<_>>();
        let second = [0.0_f32, 1.0, 0.0, 1.0]
            .into_iter()
            .flat_map(f32::to_le_bytes)
            .collect::<Vec<_>>();
        let buffers = build
            .resources
            .declare_uniforms("prepared colors", &[16, 16], Some(&[&initial, &second]))
            .map_err(|error| FrameError::FeaturePreparation {
                feature: "prepared external color",
                reason: error.to_string(),
            })?;
        let mut draw = GameDraw::fullscreen(
            "prepared external color",
            build.resources.clone(),
            program,
            external,
            Vec::new(),
        )?;
        *self.resources.lock().unwrap() = Some(build.resources.clone());
        let resources = build.resources.clone();
        let next_group = self.next_group.clone();
        let spec = GamePassSpec::new(game_id("prepared-draw-final-composite", 0))
            .at(FrameState::Final)
            .writing([ColorOutput::Frame]);
        Ok(
            build.fixed_game_pass_source(vec![spec], move |context: &mut PrepareContext<'_>| {
                let frame_index = next_group.fetch_add(1, Ordering::Relaxed);
                let group = frame_index % buffers.len();
                let import = resources
                    .import_buffer(EngineSemantic::named("frame color"), buffers[group])
                    .map_err(|error| FrameError::FeaturePreparation {
                        feature: "prepared external color",
                        reason: error.to_string(),
                    })?;
                let entry =
                    PassEntry::new(PassSlot::Game(game_id("prepared-draw-final-composite", 0)));
                let target = PassTarget::of(context, entry)?;
                let state = target.render_state(RasterState {
                    cull: None,
                    front_face: if frame_index > 1 {
                        wgpu::FrontFace::Cw
                    } else {
                        wgpu::FrontFace::Ccw
                    },
                    alpha_to_coverage: false,
                });
                Ok(vec![draw_prepare(
                    context,
                    &mut draw,
                    entry,
                    &state,
                    &[import],
                )?])
            }),
        )
    }
}

fn draw_prepare(
    context: &PrepareContext<'_>,
    draw: &mut GameDraw,
    entry: PassEntry,
    state: &worldrunner_render_program::state::RenderState,
    imports: &[Import],
) -> Result<worldrunner_render_scene::compositor::ReadyDraw, FrameError> {
    draw.prepare(context, entry, state, imports)
}

fn color_program(
    resources: &worldrunner_render_scene::compositor::GameResources,
) -> Result<
    (
        worldrunner_render_program::runtime::GraphicsProgram,
        worldrunner_render_program::runtime::ExternalSet,
    ),
    FrameError,
> {
    let binding = ResourceBinding {
        at: BindingAddress { set: 0, binding: 0 },
        source: BindingSource::Engine(EngineSemantic::named("frame color")),
        visibility: wgpu::ShaderStages::FRAGMENT,
        kind: ResourceKind::Uniform { min_size: 16 },
    };
    let layout = ResourceLayout {
        bindings: vec![binding],
    };
    let runtime = resources.runtime();
    let external =
        runtime
            .external_set(layout)
            .map_err(|error| FrameError::FeaturePreparation {
                feature: "prepared external color",
                reason: error.to_string(),
            })?;
    let vertex = stage(
        "vs",
        StageKind::Vertex,
        "@vertex fn vs(@builtin(vertex_index) i: u32) -> @builtin(position) vec4<f32> { let p = array<vec2<f32>, 3>(vec2<f32>(-1.0, -1.0), vec2<f32>(3.0, -1.0), vec2<f32>(-1.0, 3.0)); return vec4<f32>(p[i], 0.0, 1.0); }",
    );
    let fragment = stage(
        "fs",
        StageKind::Fragment,
        "@group(0) @binding(0) var<uniform> color: vec4<f32>; @fragment fn fs() -> @location(0) vec4<f32> { return color; }",
    );
    let program = runtime
        .graphics_program_in(&vertex, &fragment, std::slice::from_ref(&external))
        .map_err(|error| FrameError::FeaturePreparation {
            feature: "prepared external color",
            reason: error.to_string(),
        })?;
    drop(runtime);
    Ok((program, external))
}

fn stage(entry: &str, kind: StageKind, source: &str) -> StageProgram {
    StageProgram::new(
        StageModule {
            source: StageSource::Wgsl(Arc::from(source)),
            entry_point: entry.to_owned(),
            kind,
        },
        StageDeclarations::default(),
    )
    .unwrap()
}

#[test]
fn failed_prepare_does_not_reach_recording() {
    let _session = worldrunner_render_scene::test_support::SceneTestSession::acquire();
    let scene = super::fixture::quad_scene();
    let mut rig = super::fixture::Rig::new(&scene, super::fixture::SIZE, |settings| {
        settings.game_passes = GamePasses::new().with(Arc::new(PreparationFailure));
    });
    let error = rig.render().unwrap_err();
    assert!(matches!(error, FrameError::FeaturePreparation { .. }));
}

#[test]
fn separately_prepared_frames_keep_their_external_groups() {
    let _session = worldrunner_render_scene::test_support::SceneTestSession::acquire();
    let scene = super::fixture::quad_scene();
    let observed = Arc::new(std::sync::Mutex::new(None));
    let factory = Arc::new(ColorGame {
        next_group: Arc::new(AtomicUsize::new(0)),
        resources: observed.clone(),
    });
    let mut rig = super::fixture::Rig::new(&scene, super::fixture::SIZE, |settings| {
        settings.game_passes = GamePasses::new().with(factory);
    });
    let red = rig.render().unwrap();
    let before = observed.lock().unwrap().as_ref().unwrap().runtime().stats();
    let green = rig.render().unwrap();
    let after_group_change = observed.lock().unwrap().as_ref().unwrap().runtime().stats();
    let red_after_state_change = rig.render().unwrap();
    let after_state_change = observed.lock().unwrap().as_ref().unwrap().runtime().stats();
    let center = (super::fixture::SIZE[1] / 2 * super::fixture::SIZE[0]
        + super::fixture::SIZE[0] / 2) as usize;
    assert!(red[center][0] > red[center][1] + 100);
    assert!(green[center][1] > green[center][0] + 100);
    assert!(red_after_state_change[center][0] > red_after_state_change[center][1] + 100);
    assert_eq!(after_group_change.draws_prepared, before.draws_prepared);
    assert_eq!(
        after_group_change.bind_groups_built,
        before.bind_groups_built + 1
    );
    assert_eq!(
        after_state_change.draws_prepared,
        after_group_change.draws_prepared + 1
    );
    assert_eq!(
        after_state_change.bind_groups_built,
        after_group_change.bind_groups_built
    );
}

struct ZeroUniformGame;

impl GameFeatureFactory for ZeroUniformGame {
    fn name(&self) -> &'static str {
        "zero uniform"
    }

    fn build(&self, build: &GameBuild<'_>) -> Result<Box<dyn FrameFeature>, FrameError> {
        let (program, external) = color_program(&build.resources)?;
        let buffer = build
            .resources
            .declare_uniforms("zero uniform", &[16], None)
            .map_err(|error| FrameError::FeaturePreparation {
                feature: self.name(),
                reason: error.to_string(),
            })?[0];
        let mut draw = GameDraw::fullscreen(
            self.name(),
            build.resources.clone(),
            program,
            external,
            Vec::new(),
        )?;
        let resources = build.resources.clone();
        let spec = GamePassSpec::new(game_id("prepared-draw-final-composite", 0))
            .at(FrameState::Final)
            .writing([ColorOutput::Frame]);
        Ok(
            build.fixed_game_pass_source(vec![spec], move |context: &mut PrepareContext<'_>| {
                let import = resources
                    .import_buffer(EngineSemantic::named("frame color"), buffer)
                    .map_err(|error| FrameError::FeaturePreparation {
                        feature: "zero uniform",
                        reason: error.to_string(),
                    })?;
                let entry =
                    PassEntry::new(PassSlot::Game(game_id("prepared-draw-final-composite", 0)));
                let state = PassTarget::of(context, entry)?.render_state(RasterState {
                    cull: None,
                    front_face: wgpu::FrontFace::Ccw,
                    alpha_to_coverage: false,
                });
                draw.prepare(context, entry, &state, &[import])
                    .map(|prepared| vec![prepared])
            }),
        )
    }
}

#[test]
fn submitted_draw_reads_zero_initialized_uniform_without_mapping_error() {
    let _session = worldrunner_render_scene::test_support::SceneTestSession::acquire();
    let scene = super::fixture::quad_scene();
    let mut rig = super::fixture::Rig::new(&scene, super::fixture::SIZE, |settings| {
        settings.game_passes = GamePasses::new().with(Arc::new(ZeroUniformGame));
    });
    let pixels = rig.render().unwrap();
    let center = pixels[(super::fixture::SIZE[1] / 2 * super::fixture::SIZE[0]
        + super::fixture::SIZE[0] / 2) as usize];
    assert_eq!(center, [0, 0, 0, 0]);
}

struct StencilWriteGame;

impl GameFeatureFactory for StencilWriteGame {
    fn name(&self) -> &'static str {
        "stencil write"
    }

    fn build(&self, build: &GameBuild<'_>) -> Result<Box<dyn FrameFeature>, FrameError> {
        let (program, external) = color_program(&build.resources)?;
        let mut draw = GameDraw::fullscreen(
            self.name(),
            build.resources.clone(),
            program,
            external,
            Vec::new(),
        )?;
        let spec = GamePassSpec::new(game_id("prepared-draw-final-composite", 0))
            .at(FrameState::Final)
            .writing([ColorOutput::Frame])
            .with_depth(DepthAccess::ReadOnly);
        Ok(
            build.fixed_game_pass_source(vec![spec], move |context: &mut PrepareContext<'_>| {
                let entry =
                    PassEntry::new(PassSlot::Game(game_id("prepared-draw-final-composite", 0)));
                let mut state = PassTarget::of(context, entry)?.render_state(RasterState {
                    cull: None,
                    front_face: wgpu::FrontFace::Ccw,
                    alpha_to_coverage: false,
                });
                state.stencil = Some(worldrunner_render_program::state::StencilState {
                    ops: wgpu::StencilState {
                        write_mask: 0xff,
                        ..Default::default()
                    },
                    reference: 0,
                });
                draw.prepare(context, entry, &state, &[])
                    .map(|prepared| vec![prepared])
            }),
        )
    }
}

#[test]
fn stencil_write_without_stencil_attachment_is_refused() {
    let _session = worldrunner_render_scene::test_support::SceneTestSession::acquire();
    let scene = super::fixture::quad_scene();
    let mut rig = super::fixture::Rig::new(&scene, super::fixture::SIZE, |settings| {
        settings.game_passes = GamePasses::new().with(Arc::new(StencilWriteGame));
    });
    let error = rig.render().unwrap_err();
    assert!(
        matches!(error, FrameError::FeaturePreparation { ref reason, .. }
        if reason == "pass Game(prepared-draw/prepared-draw-final-composite): the draw writes stencil the pass attaches no stencil for"),
        "{error:?}"
    );
}

struct EmptyGamePassSource;

impl GameFeatureFactory for EmptyGamePassSource {
    fn name(&self) -> &'static str {
        "empty game pass source"
    }

    fn build(&self, build: &GameBuild<'_>) -> Result<Box<dyn FrameFeature>, FrameError> {
        Ok(
            build.fixed_game_pass_source(Vec::new(), |_context: &mut PrepareContext<'_>| {
                Ok(Vec::new())
            }),
        )
    }
}

#[test]
fn empty_game_pass_plan_completes_the_frame() {
    let _session = worldrunner_render_scene::test_support::SceneTestSession::acquire();
    let scene = super::fixture::quad_scene();
    let mut rig = super::fixture::Rig::new(&scene, super::fixture::SIZE, |settings| {
        settings.game_passes = GamePasses::new().with(Arc::new(EmptyGamePassSource));
    });
    rig.render().unwrap();
}
