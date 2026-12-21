//! Prepared game draws own the exact external group selected for their frame.
use super::external::GameExternalSet;
use super::pass_target::PassTarget;
use super::plan::GamePassSpec;
use super::registry::GameBuild;
use super::resources::GameResources;
use std::ops::Range;
use std::sync::{Arc, Mutex};
use worldrunner_render_post::{
    BuildContext, DrawContext, FeatureDeclaration, FrameError, FrameFeature, PassDeclaration,
    PassEntry, PlanningViews, PrepareContext, PreparedFeature,
};
use worldrunner_render_program::record::{DrawOffsets, ProgramPass};
use worldrunner_render_program::runtime::{
    ExternalGroup, GraphicsProgram, Import, ImportedDraw, ImportedGeometry, ImportedVertexInput,
    PreparedProgramDraw,
};
use worldrunner_render_program::state::RenderState;

/// A prepared frame's draw and its own selected group.
pub struct ReadyDraw {
    entry: PassEntry,
    draw: Arc<PreparedProgramDraw>,
    group: ExternalGroup,
}

impl ReadyDraw {
    /// The pass entry this draw was prepared for.
    pub fn entry(&self) -> PassEntry {
        self.entry
    }

    fn record(&self, pass: &mut wgpu::RenderPass<'_>) {
        let mut recorder = ProgramPass::new(pass);
        recorder.bind_external(&self.group);
        recorder.record(&self.draw, &DrawOffsets::NONE);
    }
}

/// Geometry and instance range held by a generation-owned draw.
pub struct GameDrawGeometry {
    pub vertices: Vec<ImportedVertexInput>,
    pub topology: wgpu::PrimitiveTopology,
    pub geometry: ImportedGeometry,
    pub instances: Range<u32>,
}

/// A generation-owned program draw and external-group cache.
pub struct GameDraw {
    name: &'static str,
    resources: GameResources,
    program: GraphicsProgram,
    vertices: Vec<ImportedVertexInput>,
    topology: wgpu::PrimitiveTopology,
    geometry: ImportedGeometry,
    instances: Range<u32>,
    external: GameExternalSet,
    cached: Option<(PassTarget, RenderState, Arc<PreparedProgramDraw>)>,
}

impl GameDraw {
    /// Creates a draw whose buffers and runtime resources belong to `resources`.
    pub fn new(
        name: &'static str,
        resources: GameResources,
        program: GraphicsProgram,
        geometry: GameDrawGeometry,
        layout: worldrunner_render_program::runtime::ExternalSet,
        base: Vec<Import>,
    ) -> Self {
        Self {
            name,
            resources,
            program,
            vertices: geometry.vertices,
            topology: geometry.topology,
            geometry: geometry.geometry,
            instances: geometry.instances,
            external: GameExternalSet::new(layout, base),
            cached: None,
        }
    }

    /// Prepares this draw for the exact target and state of `entry`.
    pub fn prepare(
        &mut self,
        context: &PrepareContext<'_>,
        entry: PassEntry,
        state: &RenderState,
        imports: &[Import],
    ) -> Result<ReadyDraw, FrameError> {
        let target = PassTarget::of(context, entry)?;
        let group = self
            .external
            .resolve(&self.resources, imports)
            .map_err(|error| refusal(self.name, entry, &error.to_string()))?;
        let draw = self.prepare_draw(&target, state)?;
        Ok(ReadyDraw { entry, draw, group })
    }

    fn prepare_draw(
        &mut self,
        target: &PassTarget,
        state: &RenderState,
    ) -> Result<Arc<PreparedProgramDraw>, FrameError> {
        if let Some((cached_target, cached_state, draw)) = &self.cached
            && cached_target == target
            && cached_state == state
        {
            return Ok(draw.clone());
        }
        let draw = self
            .resources
            .runtime()
            .prepare_imported_draw(
                &ImportedDraw {
                    program: &self.program,
                    state,
                    vertex_inputs: &self.vertices,
                    bindings: &[],
                    imports: &[],
                    sets: &[],
                    topology: self.topology,
                    geometry: &self.geometry,
                    instances: self.instances.clone(),
                    owners: &[],
                },
                target
                    .signature()
                    .map_err(|error| refusal(self.name, target.entry(), &error.to_string()))?,
            )
            .map_err(|error| refusal(self.name, target.entry(), &error.to_string()))?;
        target.admit(self.name, &draw)?;
        let draw = Arc::new(draw);
        self.cached = Some((target.clone(), state.clone(), draw.clone()));
        Ok(draw)
    }
}

/// Builds a feature around one generation-owned callback and declared pass list.
impl GameBuild<'_> {
    /// Plans `specs` and prepares exactly one draw per declared entry, in entry order.
    pub fn draw_feature<F>(
        &self,
        specs: Vec<GamePassSpec>,
        prepare_frame: F,
    ) -> Box<dyn FrameFeature>
    where
        F: FnMut(&mut PrepareContext<'_>) -> Result<Vec<ReadyDraw>, FrameError>
            + Send
            + Sync
            + 'static,
    {
        Box::new(DrawFeature {
            targets: self.targets.clone(),
            specs,
            prepare_frame: Arc::new(Mutex::new(prepare_frame)),
        })
    }
}

struct DrawFeature<F> {
    targets: super::targets::GameTargets,
    specs: Vec<GamePassSpec>,
    prepare_frame: Arc<Mutex<F>>,
}

impl<F> FrameFeature for DrawFeature<F>
where
    F: FnMut(&mut PrepareContext<'_>) -> Result<Vec<ReadyDraw>, FrameError> + Send + Sync + 'static,
{
    fn declare(&self) -> FeatureDeclaration {
        self.specs.first().map_or_else(
            || FeatureDeclaration {
                passes: Vec::new(),
                effects: Vec::new(),
            },
            |spec| FeatureDeclaration::new(spec.entry().slot()),
        )
    }

    fn plan(
        &self,
        passes: &mut Vec<PassDeclaration>,
        views: &mut PlanningViews<'_>,
    ) -> Result<FeatureDeclaration, FrameError> {
        let mut declaration = FeatureDeclaration {
            passes: Vec::with_capacity(self.specs.len()),
            effects: Vec::new(),
        };
        for spec in &self.specs {
            declaration
                .passes
                .push(self.targets.plan_pass(spec, passes, views)?);
        }
        Ok(declaration)
    }

    fn build(&self, _context: &BuildContext<'_>) -> Result<Box<dyn PreparedFeature>, FrameError> {
        Ok(Box::new(DrawPrepared {
            entries: self.specs.iter().map(GamePassSpec::entry).collect(),
            prepare_frame: self.prepare_frame.clone(),
            ready: Vec::new(),
        }))
    }
}

struct DrawPrepared<F> {
    entries: Vec<PassEntry>,
    prepare_frame: Arc<Mutex<F>>,
    ready: Vec<ReadyDraw>,
}

impl<F> PreparedFeature for DrawPrepared<F>
where
    F: FnMut(&mut PrepareContext<'_>) -> Result<Vec<ReadyDraw>, FrameError> + Send + Sync + 'static,
{
    fn prepare(&mut self, context: &mut PrepareContext<'_>) -> Result<(), FrameError> {
        self.ready.clear();
        let mut callback = self
            .prepare_frame
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let ready = callback(context)?;
        drop(callback);
        let actual: Vec<_> = ready.iter().map(ReadyDraw::entry).collect();
        if !entries_match(&self.entries, &actual) {
            return Err(refusal(
                "game draw feature",
                self.entries.first().copied().unwrap_or_else(|| {
                    PassEntry::new(worldrunner_render_post::PassSlot::Game(
                        worldrunner_render_post::GamePlace::BeforeOpaque,
                    ))
                }),
                "prepared entries differ from declared entries",
            ));
        }
        self.ready = ready;
        Ok(())
    }

    fn draw(
        &self,
        context: &DrawContext,
        pass: &mut wgpu::RenderPass<'_>,
    ) -> worldrunner_render_post::DrawRecord {
        if let Some(draw) = self.ready.iter().find(|draw| draw.entry == context.entry) {
            draw.record(pass);
        }
        worldrunner_render_post::DrawRecord::none()
    }
}

fn refusal(name: &'static str, entry: PassEntry, reason: &str) -> FrameError {
    FrameError::FeaturePreparation {
        feature: name,
        reason: format!("pass {entry}: {reason}"),
    }
}

fn entries_match(expected: &[PassEntry], actual: &[PassEntry]) -> bool {
    expected == actual
}

#[cfg(test)]
#[path = "prepared_draw_tests.rs"]
mod tests;
