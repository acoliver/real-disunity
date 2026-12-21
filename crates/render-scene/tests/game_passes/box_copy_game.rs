//! A game that fills the frame colour with a synthetic pattern after opaque, then runs the
//! engine box copy over the resulting colour snapshot into a `HalfFrame` or Frame destination,
//! and copies the snapshot back for comparison. The pattern is distinct HDR RGB with varying
//! alpha, so the CPU rule and the shader must agree channel by channel.
use super::common;
use super::fixture::Rig;
use std::sync::{Arc, Mutex};
use worldrunner_render_post::{
    BuildContext, DrawContext, FeatureDeclaration, FrameError, FrameFeature, GamePlace,
    PassDeclaration, PassEntry, PassSlot, PlanningViews, PrepareContext, PreparedFeature,
};
use worldrunner_render_program::binding::{EngineSemantic, ResourceLayout};
use worldrunner_render_program::module::StageDeclarations;
use worldrunner_render_program::runtime::{
    GraphicsProgram, Import, ImportedDraw, ImportedGeometry, PreparedProgramDraw,
};
use worldrunner_render_program::state::RasterState;
use worldrunner_render_scene::compositor::{
    ColorOutput, FrameSnapshotHandle, GameBuild, GameFeatureFactory, GamePassSpec, GamePasses,
    GameResources, GameTargets, OpaqueBoxCopy, PassTarget, SnapshotReads, TargetDeclaration,
    TargetExtent,
};
use worldrunner_render_scene::wgpu;

pub const COPY: &str = "box copy destination";
pub const SOURCE: &str = "box copy source";

const PATTERN: &str = "
@fragment fn fs(@builtin(position) p: vec4<f32>) -> @location(0) vec4<f32> {
    let x = p.x / 64.0;
    let y = p.y / 48.0;
    return vec4<f32>(x * 2.0 + 0.25, y * 1.5 + 0.5, (x + y) * 0.75, 0.25 + 0.5 * fract(x * 3.0));
}";

const COPY_COLOR: &str = "
@group(0) @binding(0) var snapshot: texture_2d<f32>;
@fragment fn fs(@builtin(position) p: vec4<f32>) -> @location(0) vec4<f32> {
    return textureLoad(snapshot, vec2<i32>(p.xy), 0);
}";

const VERTEX: &str = "
@vertex fn vs(@builtin(vertex_index) i: u32) -> @builtin(position) vec4<f32> {
    let corner = vec2<f32>(f32((i << 1u) & 2u), f32(i & 2u));
    return vec4<f32>(corner * 2.0 - 1.0, 0.0, 1.0);
}";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CopyKind {
    Half,
    Frame,
    MixedMrt,
    NoColourRead,
    EarlyReader,
    WrongFormat,
}

pub struct CopyGame {
    kind: CopyKind,
}

impl CopyGame {
    pub fn new(kind: CopyKind) -> Self {
        Self { kind }
    }

    pub fn inventory(kind: CopyKind) -> GamePasses {
        GamePasses::new().with(Arc::new(Self::new(kind)))
    }

    fn extent(&self) -> TargetExtent {
        match self.kind {
            CopyKind::Half => TargetExtent::HalfFrame,
            _ => TargetExtent::Frame,
        }
    }

    fn copy_declaration(&self) -> TargetDeclaration {
        TargetDeclaration::new(COPY, wgpu::TextureFormat::Rgba16Float, self.extent())
            .with_usage(wgpu::TextureUsages::COPY_SRC)
    }

    fn source_declaration() -> TargetDeclaration {
        TargetDeclaration::new(
            SOURCE,
            wgpu::TextureFormat::Rgba16Float,
            TargetExtent::Frame,
        )
        .with_usage(wgpu::TextureUsages::COPY_SRC)
    }
}

impl GameFeatureFactory for CopyGame {
    fn name(&self) -> &'static str {
        "box copy game"
    }

    fn snapshot_reads(&self) -> SnapshotReads {
        SnapshotReads {
            color: true,
            ..SnapshotReads::NONE
        }
    }

    fn targets(&self) -> Vec<TargetDeclaration> {
        vec![self.copy_declaration(), Self::source_declaration()]
    }

    fn build(&self, context: &GameBuild<'_>) -> Result<Box<dyn FrameFeature>, FrameError> {
        let runtime = context.resources.runtime();
        let unfiltered = wgpu::TextureSampleType::Float { filterable: false };
        let program = |body: &str, bindings: Vec<_>| {
            common::graphics(
                &runtime,
                &format!("{VERTEX}{body}"),
                "vs",
                "fs",
                StageDeclarations::default(),
                StageDeclarations {
                    resources: ResourceLayout::new(bindings),
                    constants: Vec::new(),
                },
            )
        };
        let programs = Programs {
            pattern: program(PATTERN, Vec::new()),
            copy_color: program(
                COPY_COLOR,
                vec![common::texture_binding(0, "snapshot.color", unfiltered)],
            ),
        };
        let place = if self.kind == CopyKind::EarlyReader {
            GamePlace::AfterOpaque
        } else {
            GamePlace::AfterOpaqueSnapshots
        };
        let output = if self.kind == CopyKind::WrongFormat {
            TargetDeclaration::new(COPY, wgpu::TextureFormat::Rgba8Unorm, self.extent())
        } else {
            self.copy_declaration()
        };
        let snapshots = if self.kind == CopyKind::NoColourRead {
            SnapshotReads::NONE
        } else {
            SnapshotReads {
                color: true,
                ..SnapshotReads::NONE
            }
        };
        let spec = GamePassSpec::new(place, 0)
            .writing([ColorOutput::Target(output.layer(0))])
            .reading_snapshots(snapshots);
        let copy = OpaqueBoxCopy::new(context, &spec, &output)?;
        drop(runtime);
        Ok(Box::new(Game {
            kind: self.kind,
            targets: context.targets.clone(),
            resources: context.resources.clone(),
            snapshots: context.snapshots.clone(),
            programs,
            copy,
            draws: Arc::new(Mutex::new(Vec::new())),
        }))
    }
}

#[derive(Clone)]
struct Programs {
    pattern: GraphicsProgram,
    copy_color: GraphicsProgram,
}

struct Game {
    kind: CopyKind,
    targets: GameTargets,
    resources: GameResources,
    snapshots: FrameSnapshotHandle,
    programs: Programs,
    copy: OpaqueBoxCopy,
    draws: Arc<Mutex<Vec<(PassEntry, PreparedProgramDraw)>>>,
}

const PATTERN_ENTRY: PassEntry = PassEntry::nth(PassSlot::Game(GamePlace::AfterOpaque), 0);
const BOX_ENTRY: PassEntry = PassEntry::nth(PassSlot::Game(GamePlace::AfterOpaqueSnapshots), 0);
const SOURCE_ENTRY: PassEntry = PassEntry::nth(PassSlot::Game(GamePlace::AfterOpaqueSnapshots), 1);

impl Game {
    fn extent(&self) -> TargetExtent {
        match self.kind {
            CopyKind::Half => TargetExtent::HalfFrame,
            _ => TargetExtent::Frame,
        }
    }

    fn copy_layer(&self) -> worldrunner_render_post::ResourceRef {
        TargetDeclaration::new(COPY, wgpu::TextureFormat::Rgba16Float, self.extent()).layer(0)
    }

    fn source_layer() -> worldrunner_render_post::ResourceRef {
        TargetDeclaration::new(
            SOURCE,
            wgpu::TextureFormat::Rgba16Float,
            TargetExtent::Frame,
        )
        .layer(0)
    }

    fn specs(&self) -> Vec<GamePassSpec> {
        let color_read = SnapshotReads {
            color: true,
            ..SnapshotReads::NONE
        };
        match self.kind {
            CopyKind::NoColourRead => vec![
                GamePassSpec::new(GamePlace::AfterOpaqueSnapshots, 0)
                    .writing([ColorOutput::Target(self.copy_layer())]),
            ],
            CopyKind::EarlyReader => vec![
                GamePassSpec::new(GamePlace::AfterOpaque, 0)
                    .writing([ColorOutput::Target(self.copy_layer())])
                    .reading_snapshots(color_read),
            ],
            CopyKind::WrongFormat => vec![
                GamePassSpec::new(GamePlace::AfterOpaqueSnapshots, 0)
                    .writing([ColorOutput::Target(
                        TargetDeclaration::new(
                            COPY,
                            wgpu::TextureFormat::Rgba8Unorm,
                            self.extent(),
                        )
                        .layer(0),
                    )])
                    .reading_snapshots(color_read),
            ],
            CopyKind::MixedMrt => vec![
                GamePassSpec::new(GamePlace::AfterOpaqueSnapshots, 0)
                    .writing([
                        ColorOutput::Target(
                            TargetDeclaration::new(
                                COPY,
                                wgpu::TextureFormat::Rgba16Float,
                                TargetExtent::HalfFrame,
                            )
                            .layer(0),
                        ),
                        ColorOutput::Target(Self::source_layer()),
                    ])
                    .reading_snapshots(color_read),
            ],
            CopyKind::Half | CopyKind::Frame => vec![
                GamePassSpec::new(GamePlace::AfterOpaque, 0).writing([ColorOutput::Frame]),
                GamePassSpec::new(GamePlace::AfterOpaqueSnapshots, 0)
                    .writing([ColorOutput::Target(self.copy_layer())])
                    .reading_snapshots(color_read),
                GamePassSpec::new(GamePlace::AfterOpaqueSnapshots, 1)
                    .writing([ColorOutput::Target(Self::source_layer())])
                    .reading_snapshots(color_read),
            ],
        }
    }
}

impl FrameFeature for Game {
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
        let mut declared = Vec::new();
        for spec in self.specs() {
            declared.push(self.targets.plan_pass(&spec, passes, views)?);
        }
        Ok(FeatureDeclaration {
            passes: declared,
            effects: Vec::new(),
        })
    }

    fn build(&self, _context: &BuildContext<'_>) -> Result<Box<dyn PreparedFeature>, FrameError> {
        Ok(Box::new(Frame {
            game: Arc::new(GameShared {
                resources: self.resources.clone(),
                snapshots: self.snapshots.clone(),
                programs: self.programs.clone(),
                copy: self.copy.clone(),
                draws: self.draws.clone(),
            }),
        }))
    }
}

#[derive(Clone)]
struct GameShared {
    resources: GameResources,
    snapshots: FrameSnapshotHandle,
    programs: Programs,
    copy: OpaqueBoxCopy,
    draws: Arc<Mutex<Vec<(PassEntry, PreparedProgramDraw)>>>,
}

struct Frame {
    game: Arc<GameShared>,
}

impl Frame {
    fn prepare_simple(
        &self,
        context: &mut PrepareContext<'_>,
        entry: PassEntry,
        program: &GraphicsProgram,
        imports: &[Import],
    ) -> Result<(), FrameError> {
        let target = PassTarget::of(context, entry)?;
        let state = target.render_state(RasterState {
            cull: None,
            front_face: wgpu::FrontFace::Ccw,
            alpha_to_coverage: false,
        });
        let draw = self
            .game
            .resources
            .runtime()
            .prepare_imported_draw(
                &ImportedDraw {
                    program,
                    state: &state,
                    vertex_inputs: &[],
                    bindings: &[],
                    imports,
                    sets: &[],
                    topology: wgpu::PrimitiveTopology::TriangleList,
                    geometry: &ImportedGeometry::Vertices { first: 0, count: 3 },
                    instances: 0..1,
                    owners: &[],
                },
                target
                    .signature()
                    .map_err(|error| FrameError::FeaturePreparation {
                        feature: "box copy game",
                        reason: error.to_string(),
                    })?,
            )
            .map_err(|error| FrameError::FeaturePreparation {
                feature: "box copy game",
                reason: error.to_string(),
            })?;
        target.admit("box copy game", &draw)?;
        self.game.draws.lock().unwrap().push((entry, draw));
        Ok(())
    }
}

impl PreparedFeature for Frame {
    fn prepare(&mut self, context: &mut PrepareContext<'_>) -> Result<(), FrameError> {
        self.game.draws.lock().unwrap().clear();
        let lent = self.game.snapshots.current()?;
        let source = lent.color.as_ref().ok_or(FrameError::FeaturePreparation {
            feature: "box copy game",
            reason: "no colour snapshot".to_owned(),
        })?;
        self.prepare_simple(context, PATTERN_ENTRY, &self.game.programs.pattern, &[])?;
        let draw = self.game.copy.prepare(context, BOX_ENTRY)?;
        self.game.draws.lock().unwrap().push((BOX_ENTRY, draw));
        let imports = [Import::texture(
            EngineSemantic::named("snapshot.color"),
            source.texture.clone(),
            source.view.clone(),
        )];
        self.prepare_simple(
            context,
            SOURCE_ENTRY,
            &self.game.programs.copy_color,
            &imports,
        )?;
        Ok(())
    }

    fn draw(
        &self,
        context: &DrawContext,
        pass: &mut wgpu::RenderPass<'_>,
    ) -> worldrunner_render_post::DrawRecord {
        let draws = self.game.draws.lock().unwrap();
        let (_, draw) = draws
            .iter()
            .find(|(entry, _)| *entry == context.entry)
            .expect("prepared");
        worldrunner_render_program::record::ProgramPass::new(pass)
            .record(draw, &worldrunner_render_program::record::DrawOffsets::NONE);
        worldrunner_render_post::DrawRecord::none()
    }
}

pub fn read_half_grid(rig: &Rig, texture: &wgpu::Texture) -> Vec<[f32; 4]> {
    rig.read_half(texture)
}

pub fn read_target(rig: &Rig) -> Result<Vec<[f32; 4]>, FrameError> {
    let texture = rig.renderer.game_targets().texture(SOURCE).map_err(|_| {
        FrameError::FeaturePreparation {
            feature: "box copy test",
            reason: "no source".to_owned(),
        }
    })?;
    Ok(rig.read_half(&texture))
}
