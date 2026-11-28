//! The deferred terrain game's pass after the depth prepass. The game replaces the terrain
//! surface, so the stock prepass draws no terrain; this pass draws the lent chunks into the
//! frame's depth and the prepass normals, as the stock terrain's metadata fragment writes them.
//! It completes the depth prefix that shadow depth fitting reduces, so the game's terrain is
//! what the cascades are fitted to.
use super::deferred_terrain_chunks::{self as chunks, ChunkPass, SetZero, fragment, refusal};
use std::rc::Rc;
use std::sync::Mutex;
use worldrunner_render_gpu::configuration::AllocationBudget;
use worldrunner_render_post::{
    AttachmentView, BuildContext, DrawContext, FeatureDeclaration, FrameError, FrameFeature,
    GamePlace, PassDeclaration, PassEntry, PassSlot, PrepareContext, PreparedFeature,
};
use worldrunner_render_program::binding::{EngineSemantic, ResourceKind};
use worldrunner_render_program::runtime::{GraphicsProgram, PreparedProgramDraw, ProgramRuntime};
use worldrunner_render_program::state::RasterState;
use worldrunner_render_scene::{
    compositor::{
        ColorOutput, DepthAccess, FrameCameraHandle, FrameTerrainHandle, GameBuffer,
        GameBufferDeclaration, GameBufferUsage, GameBuild, GamePassSpec, GameResources,
        GameTargets, PassTarget,
    },
    frame::{FRAME_UNIFORM_BYTES, metadata::FrameProduct},
    wgpu,
};

const PREFIX: PassEntry = PassEntry::nth(PassSlot::Game(GamePlace::AfterDepthPrepass), 0);

/// The prepass normal and coverage of each pixel: the view-space normal of the stock terrain's
/// material at the pixel, and full coverage.
const PREFIX_WGSL: &str = "
@group(0) @binding(4) var<uniform> view: mat4x4<f32>;
@fragment fn fs(v: Varying) -> @location(0) vec4<f32> {
    let point = terrain_point_material(point_of(v));
    return vec4<f32>(normalize((view * vec4<f32>(point.normal, 0.0)).xyz), 1.0);
}";

/// The pass after the depth prepass, built for `context`.
pub(super) fn build(context: &GameBuild<'_>) -> Box<dyn FrameFeature> {
    let runtime = ProgramRuntime::new(
        context.context.device().clone(),
        context.context.submission().clone(),
        AllocationBudget(1 << 24),
    );
    Box::new(Prefix {
        targets: context.targets.clone(),
        parts: Rc::new(Parts {
            camera: context.camera.clone(),
            terrain: context.terrain.clone(),
            frame: uniform(
                &context.resources,
                "deferred prefix frame",
                FRAME_UNIFORM_BYTES,
            ),
            view: uniform(&context.resources, "deferred prefix view", 64),
            resources: context.resources.clone(),
            state: Mutex::new(State {
                runtime,
                program: None,
                draws: Vec::new(),
            }),
        }),
    })
}

fn uniform(resources: &GameResources, label: &str, bytes: usize) -> GameBuffer {
    resources
        .declare_buffer(&GameBufferDeclaration {
            label,
            usage: GameBufferUsage::Uniform,
            contents: &vec![0; bytes],
        })
        .unwrap()
}

struct Parts {
    camera: FrameCameraHandle,
    terrain: FrameTerrainHandle,
    /// The game's copies of the frame uniform and of the view transform.
    frame: GameBuffer,
    view: GameBuffer,
    resources: GameResources,
    state: Mutex<State>,
}

struct State {
    runtime: ProgramRuntime,
    /// Made at the first frame, over the material the frame lends.
    program: Option<GraphicsProgram>,
    /// The chunk draws of the frame being prepared.
    draws: Vec<PreparedProgramDraw>,
}

#[derive(Clone)]
struct Prefix {
    targets: GameTargets,
    parts: Rc<Parts>,
}

impl FrameFeature for Prefix {
    fn declare(&self) -> FeatureDeclaration {
        FeatureDeclaration {
            passes: Vec::new(),
            effects: Vec::new(),
        }
    }

    /// Plans nothing in a frame without a depth prepass.
    fn plan(
        &self,
        passes: &mut Vec<PassDeclaration>,
        views: &mut Vec<AttachmentView>,
    ) -> Result<FeatureDeclaration, FrameError> {
        if !passes
            .iter()
            .any(|pass| pass.slot == PassSlot::DepthNormalPrepass)
        {
            return Ok(self.declare());
        }
        let spec = GamePassSpec::new(GamePlace::AfterDepthPrepass, 0)
            .writing([ColorOutput::Prepass(FrameProduct::normals().resource())])
            .with_depth(DepthAccess::ReadWrite);
        Ok(FeatureDeclaration {
            passes: vec![self.targets.plan_pass(&spec, passes, views)?],
            effects: Vec::new(),
        })
    }

    fn build(&self, _context: &BuildContext<'_>) -> Result<Box<dyn PreparedFeature>, FrameError> {
        Ok(Box::new(self.clone()))
    }
}

impl PreparedFeature for Prefix {
    fn prepare(&mut self, context: &mut PrepareContext<'_>) -> Result<(), FrameError> {
        // A frame without the prepass plans no pass of this feature and still prepares it.
        if context.pass(PREFIX).is_err() {
            return Ok(());
        }
        let parts = &*self.parts;
        let camera = parts.camera.current()?;
        parts
            .resources
            .write(context, parts.frame, 0, &camera.uniform)
            .map_err(|error| refusal(&error))?;
        parts
            .resources
            .write(context, parts.view, 0, &chunks::bytes(camera.view))
            .map_err(|error| refusal(&error))?;
        let frame = parts
            .resources
            .import_buffer(EngineSemantic::named("scene.frame"), parts.frame)
            .map_err(|error| refusal(&error))?;
        let Some(material) = chunks::material(&parts.terrain)? else {
            parts.state.lock().unwrap().draws.clear();
            return Ok(());
        };
        let mut imports = chunks::material_imports(&material, Some(frame));
        imports.push(
            parts
                .resources
                .import_buffer(EngineSemantic::named("deferred.view"), parts.view)
                .map_err(|error| refusal(&error))?,
        );
        let lent = parts.terrain.current().ok().flatten().unwrap_or_default();
        let target = PassTarget::of(context, PREFIX)?;
        let mut state = parts.state.lock().unwrap();
        let State {
            runtime,
            program,
            draws,
        } = &mut *state;
        let program = program.get_or_insert_with(|| {
            let view = fragment(
                (0, 4),
                "deferred.view",
                ResourceKind::Uniform { min_size: 64 },
            );
            chunks::program(
                runtime,
                &material,
                PREFIX_WGSL,
                SetZero::Imported(vec![view]),
            )
        });
        let mut pass = ChunkPass {
            runtime,
            program,
            target: &target,
            state: target.render_state(RasterState {
                cull: None,
                front_face: camera.front_face,
                alpha_to_coverage: false,
            }),
            imports: &imports,
        };
        *draws = pass.draws(context.device(), &lent, camera.view_projection)?;
        Ok(())
    }

    fn draw(&self, _context: &DrawContext, pass: &mut wgpu::RenderPass<'_>) {
        for draw in &self.parts.state.lock().unwrap().draws {
            draw.record(pass);
        }
    }
}
