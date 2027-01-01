//! A game pass that draws the packed skinned level from the resident scene mesh snapshot.
use super::super::*;
use crate::compositor::{
    ColorOutput, FrameSceneMeshes, FrameSceneMeshesHandle, GameBuild, GameFeatureFactory,
    GamePassSpec, GamePasses, GameResources, GameTargets, PassTarget, TargetDeclaration,
    TargetExtent,
};
use std::sync::Arc;
use worldrunner_render_plan::MeshHandle;
use worldrunner_render_post::{
    BuildContext, DrawContext, FeatureDeclaration, FrameError, FrameFeature, FrameState,
    GameFeatureId, GamePassId, PassDeclaration, PlanningViews, PrepareContext, PreparedFeature,
    ResourceRef,
};
use worldrunner_render_program::binding::{
    BindingAddress, BindingSource, EngineSemantic, ResourceBinding, ResourceKind, ResourceLayout,
    StorageAccess,
};
use worldrunner_render_program::module::{
    StageDeclarations, StageKind, StageModule, StageProgram, StageSource,
};
use worldrunner_render_program::record::{DrawOffsets, ProgramPass};
use worldrunner_render_program::runtime::{
    GraphicsProgram, Import, ImportedDraw, ImportedGeometry, PreparedProgramDraw,
};
use worldrunner_render_program::state::RasterState;

const TARGET: &str = "borrowed.skinned";
const ENTRY: worldrunner_render_post::PassEntry = worldrunner_render_post::PassEntry::nth(
    worldrunner_render_post::PassSlot::Game(GamePassId {
        feature: GameFeatureId::new("borrowed"),
        pass: "borrowed-skinned",
        index: 0,
    }),
    0,
);
const WGSL: &str = "
@group(0) @binding(0) var<storage, read> palette: array<vec4<f32>>;
struct Params { unpack: vec4<f32>, pose_start: u32 }
@group(0) @binding(1) var<uniform> params: Params;
struct Out { @builtin(position) position: vec4<f32> }
fn joint_position(p: vec3<f32>, joint: u32) -> vec3<f32> {
    let row = (params.pose_start + joint) * 3u;
    let point = vec4<f32>(p, 1.0);
    return vec3<f32>(dot(palette[row], point), dot(palette[row + 1u], point), dot(palette[row + 2u], point));
}
@vertex fn vs(@location(0) position: vec3<f32>, @location(12) skin: vec2<u32>) -> Out {
    let bind = position * params.unpack.xyz;
    var p = bind;
    if (skin.y != 0u) {
        var blended = vec3<f32>(0.0);
        for (var lane = 0u; lane < 4u; lane++) {
            let joint = (skin.x >> (lane * 8u)) & 255u;
            let weight = (skin.y >> (lane * 8u)) & 255u;
            blended += joint_position(bind, joint) * (f32(weight) / 255.0);
        }
        p = blended;
    }
    var out: Out;
    out.position = vec4<f32>(p.x / 2.2, p.y / 1.4, 0.5, 1.0);
    return out;
}
@fragment fn fs() -> @location(0) vec4<f32> { return vec4<f32>(0.9, 0.2, 0.1, 1.0); }
";

#[derive(Clone)]
struct BorrowedFactory;

impl GameFeatureFactory for BorrowedFactory {
    fn name(&self) -> &'static str {
        TARGET
    }

    fn targets(&self, _frame: &worldrunner_render_post::FrameConfig) -> Vec<TargetDeclaration> {
        vec![
            TargetDeclaration::new(
                TARGET,
                wgpu::TextureFormat::Rgba8Unorm,
                TargetExtent::Fixed([256, 128]),
            )
            .with_usage(wgpu::TextureUsages::COPY_SRC),
        ]
    }

    fn build(&self, context: &GameBuild<'_>) -> Result<Box<dyn FrameFeature>, FrameError> {
        let runtime = context.resources.runtime();
        let palette = ResourceBinding {
            at: BindingAddress { set: 0, binding: 0 },
            source: BindingSource::Engine(EngineSemantic::named("game.skin_palette")),
            visibility: wgpu::ShaderStages::VERTEX,
            kind: ResourceKind::Storage {
                access: StorageAccess::ReadOnly,
                min_size: 0,
            },
        };
        let unpack = ResourceBinding {
            at: BindingAddress { set: 0, binding: 1 },
            source: BindingSource::Engine(EngineSemantic::named("game.declared_unpack")),
            visibility: wgpu::ShaderStages::VERTEX,
            kind: ResourceKind::Uniform { min_size: 32 },
        };
        let stage = |entry: &str, kind, resources| {
            StageProgram::new(
                StageModule {
                    source: StageSource::Wgsl(Arc::from(WGSL)),
                    entry_point: entry.into(),
                    kind,
                },
                StageDeclarations {
                    resources,
                    constants: Vec::new(),
                },
            )
            .map_err(|error| FrameError::FeaturePreparation {
                feature: TARGET,
                reason: error.to_string(),
            })
        };
        let program = runtime
            .graphics_program(
                &stage(
                    "vs",
                    StageKind::Vertex,
                    ResourceLayout::new(vec![palette, unpack]),
                )?,
                &stage("fs", StageKind::Fragment, ResourceLayout::default())?,
            )
            .map_err(|error| FrameError::FeaturePreparation {
                feature: TARGET,
                reason: error.to_string(),
            })?;
        Ok(Box::new(BorrowedFeature {
            targets: context.targets.clone(),
            resources: context.resources.clone(),
            meshes: context.scene_meshes.clone(),
            program,
            draw: None,
        }))
    }
}

struct BorrowedFeature {
    targets: GameTargets,
    resources: GameResources,
    meshes: FrameSceneMeshesHandle,
    program: GraphicsProgram,
    draw: Option<PreparedProgramDraw>,
}

impl FrameFeature for BorrowedFeature {
    fn declare(&self) -> FeatureDeclaration {
        FeatureDeclaration {
            passes: Vec::new(),
            effects: Vec::new(),
        }
    }

    fn plan(
        &self,
        passes: &mut Vec<PassDeclaration>,
        views: &mut PlanningViews<'_>,
    ) -> Result<FeatureDeclaration, FrameError> {
        let spec = GamePassSpec::new(GamePassId {
            feature: GameFeatureId::new("borrowed"),
            pass: "borrowed-skinned",
            index: 0,
        })
        .at(FrameState::UnderOpaque)
        .writing([ColorOutput::Target(ResourceRef::new(TARGET))]);
        Ok(FeatureDeclaration {
            passes: vec![self.targets.plan_pass(&spec, passes, views)?],
            effects: Vec::new(),
        })
    }

    fn build(&self, _: &BuildContext<'_>) -> Result<Box<dyn PreparedFeature>, FrameError> {
        Ok(Box::new(Self {
            targets: self.targets.clone(),
            resources: self.resources.clone(),
            meshes: self.meshes.clone(),
            program: self.program.clone(),
            draw: None,
        }))
    }
}

fn params_import(device: &wgpu::Device, unpack: [f32; 4], pose_start: u32) -> Import {
    use wgpu::util::DeviceExt;
    let contents = unpack
        .iter()
        .flat_map(|value| value.to_le_bytes())
        .chain(pose_start.to_le_bytes())
        .chain([0_u8; 12])
        .collect::<Vec<_>>();
    let buffer = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
        label: Some("borrowed skinned unpack and pose"),
        contents: &contents,
        usage: wgpu::BufferUsages::UNIFORM,
    });
    Import::buffer(EngineSemantic::named("game.declared_unpack"), buffer)
}

impl BorrowedFeature {
    fn prepare_draw(
        &self,
        context: &mut PrepareContext<'_>,
        meshes: &FrameSceneMeshes,
    ) -> Result<PreparedProgramDraw, FrameError> {
        let mesh = MeshHandle::from_raw(0);
        let vertices = meshes.vertex_input(mesh, 0)?;
        let unpack = meshes
            .declared_unpack(mesh, 0)?
            .expect("packed skinned mesh declares unpack values");
        let pose_start = meshes
            .skin_pose_start(worldrunner_render_plan::SkinPoseHandle::from_raw(0))
            .expect("pose zero has a resident palette range");
        let device = self.resources.runtime().device().clone();
        let imports = [
            meshes
                .import_skin_palette(EngineSemantic::named("game.skin_palette"))
                .expect("packed skinned mesh has a resident skin palette"),
            params_import(&device, unpack, pose_start),
        ];
        let geometry =
            ImportedGeometry::Indexed(meshes.indices(mesh, 0, 0..meshes.index_count(mesh, 0)?)?);
        let target = PassTarget::of(context, ENTRY)?;
        let state = target.render_state(RasterState {
            cull: None,
            front_face: wgpu::FrontFace::Ccw,
            alpha_to_coverage: false,
        });
        let draw = self
            .resources
            .runtime()
            .prepare_imported_draw(
                &ImportedDraw {
                    program: &self.program,
                    state: &state,
                    vertex_inputs: &[vertices],
                    bindings: &[],
                    imports: &imports,
                    sets: &[],
                    topology: wgpu::PrimitiveTopology::TriangleList,
                    geometry: &geometry,
                    instances: 0..1,
                    owners: &[],
                },
                target
                    .signature()
                    .map_err(|error| FrameError::FeaturePreparation {
                        feature: TARGET,
                        reason: error.to_string(),
                    })?,
            )
            .map_err(|error| FrameError::FeaturePreparation {
                feature: TARGET,
                reason: error.to_string(),
            })?;
        target.admit(TARGET, &draw)?;
        Ok(draw)
    }
}

impl PreparedFeature for BorrowedFeature {
    fn prepare(&mut self, context: &mut PrepareContext<'_>) -> Result<(), FrameError> {
        let meshes = self.meshes.current()?;
        self.draw = Some(self.prepare_draw(context, &meshes)?);
        Ok(())
    }

    fn draw(
        &self,
        context: &DrawContext,
        pass: &mut wgpu::RenderPass<'_>,
    ) -> worldrunner_render_post::DrawRecord {
        assert_eq!(
            context.entry, ENTRY,
            "borrowed mesh draws in its planned pass"
        );
        if let Some(draw) = &self.draw {
            ProgramPass::new(pass).record(draw, &DrawOffsets::NONE);
        }
        worldrunner_render_post::DrawRecord::none()
    }
}

/// Installs the feature before the first draw; route targets must be registered on this scheduler.
pub(super) fn install(
    renderer: &mut ShadowedScene,
    scheduler: &mut crate::compositor::FrameRenderer,
    context: &GpuContext,
) {
    renderer.scene_mut().register_deferred_route(scheduler);
    GamePasses::new()
        .with(Arc::new(BorrowedFactory))
        .install(scheduler, context, None)
        .expect("borrowed skinned game pass installs");
}

pub(super) fn read(
    context: &GpuContext,
    renderer: &mut ShadowedScene,
    scheduler: &mut crate::compositor::FrameRenderer,
    scene_view: &SceneView,
) -> Vec<[u8; 4]> {
    let target = OffscreenTarget::new(context.device(), scene_view.viewport())
        .expect("offscreen target allocates");
    render_target(renderer, scheduler, context, scene_view, &target)
        .expect("borrowed mesh frame draws");
    let texture = scheduler
        .game_targets()
        .texture(TARGET)
        .expect("borrowed feature target exists");
    super::super::deferred_gbuffer::read_rgba8(context, &texture)
}
