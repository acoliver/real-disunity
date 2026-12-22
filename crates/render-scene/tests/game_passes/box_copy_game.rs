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

/// One non-affine HDR texel per pattern pixel: `i` is the pixel index in
/// top-to-bottom, left-to-right order, `w` and `h` the frame extent. The values are
/// chosen so no diagonal-only averaging and no affine fit reproduces them.
pub fn pattern_texel(index: u32, width: u32, height: u32) -> [f32; 4] {
    let x = f32::from(u16::try_from(index % width).expect("test coordinate fits f32 exactly"));
    let y = f32::from(u16::try_from(index / width).expect("test coordinate fits f32 exactly"));
    let width_f = f32::from(u16::try_from(width).expect("test width fits f32 exactly"));
    let height_f = f32::from(u16::try_from(height).expect("test height fits f32 exactly"));
    let x_fraction = x / width_f;
    let y_fraction = y / height_f;
    let curved = (x_fraction * 2.0 + 0.25).fract();
    let red = 0.1 + 2.3 * curved * curved + 0.7 * y_fraction;
    let green = 0.2 + 1.9 * x_fraction * x_fraction * y_fraction + 0.5 * x_fraction;
    let blue = 0.05 + 3.1 * (x_fraction * y_fraction).fract() + 0.2 * y_fraction;
    let alpha = 0.3 + 0.4 * ((x + 2.0 * y) % 3.0) / 2.0;
    [red, green, blue, alpha]
}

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
    ExtraSnapshotRead,
    ExtraTargetRead,
    ExtraMipRead,
    ExtraFrameRead,
    ExtraOutput,
    ExtraDepth,
    AbsentSource,
    Patterned4x4,
    Patterned5x3,
    Patterned1x5,
    Patterned1x1,
    WrongLiveExtent,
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
            CopyKind::Half | CopyKind::MixedMrt | CopyKind::WrongLiveExtent => {
                TargetExtent::HalfFrame
            }
            _ => TargetExtent::Frame,
        }
    }

    pub fn patterned_size(&self) -> Option<[u32; 2]> {
        match self.kind {
            CopyKind::Patterned4x4 => Some([4, 4]),
            CopyKind::Patterned5x3 => Some([5, 3]),
            CopyKind::Patterned1x5 => Some([1, 5]),
            CopyKind::Patterned1x1 => Some([1, 1]),
            _ => None,
        }
    }

    pub fn pattern_body(size: [u32; 2]) -> String {
        format!(
            "
@fragment fn fs(@builtin(position) p: vec4<f32>) -> @location(0) vec4<f32> {{
    let i = u32(p.y) * {w}u + u32(p.x);
    let x = f32(i % {w}u);
    let y = f32(i / {w}u);
    let xf = x / {w}.0;
    let yf = y / {h}.0;
    let z = fract(xf * 2.0 + 0.25);
    return vec4<f32>(
        0.1 + 2.3 * z * z + 0.7 * yf,
        0.2 + 1.9 * xf * xf * yf + 0.5 * xf,
        0.05 + 3.1 * fract(xf * yf) + 0.2 * yf,
        0.3 + 0.4 * f32((u32(x) + 2u * u32(y)) % 3u) / 2.0);
}}",
            w = size[0],
            h = size[1]
        )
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

    fn program_with(
        context: &GameBuild<'_>,
        body: &str,
        bindings: Vec<worldrunner_render_program::binding::ResourceBinding>,
    ) -> GraphicsProgram {
        let runtime = context.resources.runtime();
        let program = common::graphics(
            &runtime,
            &format!("{VERTEX}{body}"),
            "vs",
            "fs",
            StageDeclarations::default(),
            StageDeclarations {
                resources: ResourceLayout::new(bindings),
                constants: Vec::new(),
            },
        );
        drop(runtime);
        program
    }

    fn standard_programs(context: &GameBuild<'_>) -> Programs {
        Programs {
            pattern: Self::program_with(context, PATTERN, Vec::new()),
            copy_color: Self::program_with(
                context,
                COPY_COLOR,
                vec![common::texture_binding(
                    0,
                    "snapshot.color",
                    wgpu::TextureSampleType::Float { filterable: false },
                )],
            ),
        }
    }

    fn patterned_programs(context: &GameBuild<'_>, size: [u32; 2]) -> Programs {
        let body = Self::pattern_body(size);
        Programs {
            pattern: Self::program_with(context, &body, Vec::new()),
            copy_color: Self::program_with(
                context,
                COPY_COLOR,
                vec![common::texture_binding(
                    0,
                    "snapshot.color",
                    wgpu::TextureSampleType::Float { filterable: false },
                )],
            ),
        }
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
        let programs = if let Some(size) = self.patterned_size() {
            Self::patterned_programs(context, size)
        } else {
            Self::standard_programs(context)
        };
        let output = if self.kind == CopyKind::WrongFormat {
            TargetDeclaration::new(COPY, wgpu::TextureFormat::Rgba8Unorm, self.extent())
        } else {
            self.copy_declaration()
        };
        let copy = OpaqueBoxCopy::new(context, &box_pass_spec(self.kind), &output)?;
        let Some(box_spec) = game_specs(self.kind)
            .into_iter()
            .find(|spec| spec.entry() == BOX_ENTRY)
        else {
            return Err(FrameError::FeaturePreparation {
                feature: "box copy game",
                reason: format!("no {BOX_ENTRY} pass for {:?}", self.kind),
            });
        };
        let entry = if self.kind == CopyKind::WrongLiveExtent {
            SOURCE_ENTRY
        } else {
            BOX_ENTRY
        };
        let box_feature = context
            .draw_feature(vec![box_spec], move |context: &mut PrepareContext<'_>| {
                Ok(vec![copy.prepare(context, entry)?])
            });
        Ok(Box::new(Game {
            kind: self.kind,
            targets: context.targets.clone(),
            resources: context.resources.clone(),
            snapshots: context.snapshots.clone(),
            programs,
            box_feature,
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
    box_feature: Box<dyn FrameFeature>,
    draws: Draws,
}

/// A prepared draw and the entry it was prepared for.
type Draws = Arc<Mutex<Vec<(PassEntry, Arc<PreparedProgramDraw>)>>>;

const PATTERN_ENTRY: PassEntry = PassEntry::nth(PassSlot::Game(GamePlace::AfterOpaque), 0);
pub const BOX_ENTRY: PassEntry = PassEntry::nth(PassSlot::Game(GamePlace::AfterOpaqueSnapshots), 0);
pub const SOURCE_ENTRY: PassEntry =
    PassEntry::nth(PassSlot::Game(GamePlace::AfterOpaqueSnapshots), 1);

fn extent_of(kind: CopyKind) -> TargetExtent {
    match kind {
        CopyKind::Half | CopyKind::MixedMrt | CopyKind::WrongLiveExtent => TargetExtent::HalfFrame,
        _ => TargetExtent::Frame,
    }
}

fn copy_declaration_of(kind: CopyKind) -> TargetDeclaration {
    TargetDeclaration::new(COPY, wgpu::TextureFormat::Rgba16Float, extent_of(kind))
        .with_usage(wgpu::TextureUsages::COPY_SRC)
}

fn copy_layer(kind: CopyKind) -> worldrunner_render_post::ResourceRef {
    copy_declaration_of(kind).layer(0)
}

fn source_layer() -> worldrunner_render_post::ResourceRef {
    TargetDeclaration::new(
        SOURCE,
        wgpu::TextureFormat::Rgba16Float,
        TargetExtent::Frame,
    )
    .with_usage(wgpu::TextureUsages::COPY_SRC)
    .layer(0)
}

/// The single-pass spec the box copy validates against, with the kind's refusal
/// variations applied. Kinds that `OpaqueBoxCopy::new` refuses never reach the
/// draw feature built from the declared specs.
fn box_pass_spec(kind: CopyKind) -> GamePassSpec {
    let place = if kind == CopyKind::EarlyReader {
        GamePlace::AfterOpaque
    } else {
        GamePlace::AfterOpaqueSnapshots
    };
    let output = if kind == CopyKind::WrongFormat {
        TargetDeclaration::new(COPY, wgpu::TextureFormat::Rgba8Unorm, extent_of(kind))
    } else {
        copy_declaration_of(kind)
    };
    let snapshots = match kind {
        CopyKind::NoColourRead => SnapshotReads::NONE,
        CopyKind::ExtraSnapshotRead => SnapshotReads {
            color: true,
            linear_depth: true,
            ..SnapshotReads::NONE
        },
        _ => SnapshotReads {
            color: true,
            ..SnapshotReads::NONE
        },
    };
    let mut spec = GamePassSpec::new(place, 0)
        .writing([ColorOutput::Target(output.layer(0))])
        .reading_snapshots(snapshots);
    match kind {
        CopyKind::ExtraTargetRead => spec = spec.reading([copy_layer(kind)]),
        CopyKind::ExtraMipRead => spec = spec.reading_mips([copy_layer(kind)]),
        CopyKind::ExtraFrameRead => spec = spec.sampling_frame([source_layer()]),
        CopyKind::ExtraOutput => {
            spec = spec.writing([ColorOutput::Target(source_layer())]);
        }
        CopyKind::ExtraDepth => {
            spec = spec.with_depth(worldrunner_render_scene::compositor::DepthAccess::ReadWrite);
        }
        _ => {}
    }
    spec
}

/// The three-pass list for kinds that draw a pattern, copy the colour snapshot
/// into the destination, then copy it back into the source target.
fn ordinary_specs(kind: CopyKind) -> Vec<GamePassSpec> {
    let color_read = SnapshotReads {
        color: true,
        ..SnapshotReads::NONE
    };
    vec![
        GamePassSpec::new(GamePlace::AfterOpaque, 0).writing([ColorOutput::Frame]),
        GamePassSpec::new(GamePlace::AfterOpaqueSnapshots, 0)
            .writing([ColorOutput::Target(copy_layer(kind))])
            .reading_snapshots(color_read),
        GamePassSpec::new(GamePlace::AfterOpaqueSnapshots, 1)
            .writing([ColorOutput::Target(source_layer())])
            .reading_snapshots(color_read),
    ]
}

/// The one-pass refusal-variation lists, one spec per kind. Kinds handled by
/// `ordinary_specs` and `mixed_mrt_specs` yield no spec here.
fn single_pass_specs(kind: CopyKind) -> Vec<GamePassSpec> {
    single_pass_spec_first(kind)
        .or_else(|| single_pass_spec_rest(kind))
        .map_or_else(Vec::new, |spec| vec![spec])
}

fn single_pass_spec_first(kind: CopyKind) -> Option<GamePassSpec> {
    let color_read = SnapshotReads {
        color: true,
        ..SnapshotReads::NONE
    };
    match kind {
        CopyKind::AbsentSource => Some(
            GamePassSpec::new(GamePlace::AfterOpaqueSnapshots, 0)
                .writing([ColorOutput::Target(copy_layer(kind))])
                .reading([source_layer()])
                .reading_snapshots(color_read),
        ),
        CopyKind::ExtraSnapshotRead => Some(
            GamePassSpec::new(GamePlace::AfterOpaqueSnapshots, 0)
                .writing([ColorOutput::Target(copy_layer(kind))])
                .reading_snapshots(SnapshotReads {
                    color: true,
                    linear_depth: true,
                    ..SnapshotReads::NONE
                }),
        ),
        CopyKind::ExtraTargetRead => Some(
            GamePassSpec::new(GamePlace::AfterOpaqueSnapshots, 0)
                .writing([ColorOutput::Target(copy_layer(kind))])
                .reading([copy_layer(kind)])
                .reading_snapshots(color_read),
        ),
        CopyKind::ExtraMipRead => Some(
            GamePassSpec::new(GamePlace::AfterOpaqueSnapshots, 0)
                .writing([ColorOutput::Target(copy_layer(kind))])
                .reading_mips([copy_layer(kind)])
                .reading_snapshots(color_read),
        ),
        CopyKind::ExtraFrameRead => Some(
            GamePassSpec::new(GamePlace::AfterOpaqueSnapshots, 0)
                .writing([ColorOutput::Target(copy_layer(kind))])
                .sampling_frame([source_layer()])
                .reading_snapshots(color_read),
        ),
        _ => None,
    }
}

fn single_pass_spec_rest(kind: CopyKind) -> Option<GamePassSpec> {
    let color_read = SnapshotReads {
        color: true,
        ..SnapshotReads::NONE
    };
    match kind {
        CopyKind::ExtraOutput => Some(
            GamePassSpec::new(GamePlace::AfterOpaqueSnapshots, 0)
                .writing([
                    ColorOutput::Target(copy_layer(kind)),
                    ColorOutput::Target(source_layer()),
                ])
                .reading_snapshots(color_read),
        ),
        CopyKind::ExtraDepth => Some(
            GamePassSpec::new(GamePlace::AfterOpaqueSnapshots, 0)
                .writing([ColorOutput::Target(copy_layer(kind))])
                .with_depth(worldrunner_render_scene::compositor::DepthAccess::ReadWrite)
                .reading_snapshots(color_read),
        ),
        CopyKind::NoColourRead => Some(
            GamePassSpec::new(GamePlace::AfterOpaqueSnapshots, 0)
                .writing([ColorOutput::Target(copy_layer(kind))]),
        ),
        CopyKind::EarlyReader => Some(
            GamePassSpec::new(GamePlace::AfterOpaque, 0)
                .writing([ColorOutput::Target(copy_layer(kind))])
                .reading_snapshots(color_read),
        ),
        CopyKind::WrongFormat => Some(
            GamePassSpec::new(GamePlace::AfterOpaqueSnapshots, 0)
                .writing([ColorOutput::Target(
                    TargetDeclaration::new(COPY, wgpu::TextureFormat::Rgba8Unorm, extent_of(kind))
                        .layer(0),
                )])
                .reading_snapshots(color_read),
        ),
        _ => None,
    }
}

/// The declared pass list for `kind`, in plan order.
fn game_specs(kind: CopyKind) -> Vec<GamePassSpec> {
    match kind {
        CopyKind::MixedMrt => mixed_mrt_specs(SnapshotReads {
            color: true,
            ..SnapshotReads::NONE
        }),
        CopyKind::Half
        | CopyKind::Frame
        | CopyKind::Patterned4x4
        | CopyKind::Patterned5x3
        | CopyKind::Patterned1x5
        | CopyKind::Patterned1x1
        | CopyKind::WrongLiveExtent => ordinary_specs(kind),
        _ => single_pass_specs(kind),
    }
}

fn mixed_mrt_specs(color_read: SnapshotReads) -> Vec<GamePassSpec> {
    vec![
        GamePassSpec::new(GamePlace::AfterOpaque, 0).writing([ColorOutput::Frame]),
        GamePassSpec::new(GamePlace::AfterOpaqueSnapshots, 0)
            .writing([
                ColorOutput::Target(copy_layer(CopyKind::MixedMrt)),
                ColorOutput::Target(source_layer()),
            ])
            .reading_snapshots(color_read),
    ]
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
        for spec in game_specs(self.kind) {
            if spec.entry() == BOX_ENTRY {
                declared.extend(self.box_feature.plan(passes, views)?.passes);
            } else {
                declared.push(self.targets.plan_pass(&spec, passes, views)?);
            }
        }
        Ok(FeatureDeclaration {
            passes: declared,
            effects: Vec::new(),
        })
    }

    fn build(&self, context: &BuildContext<'_>) -> Result<Box<dyn PreparedFeature>, FrameError> {
        let box_feature = self.box_feature.build(context)?;
        Ok(Box::new(Frame {
            game: Arc::new(GameShared {
                resources: self.resources.clone(),
                snapshots: self.snapshots.clone(),
                programs: self.programs.clone(),
                draws: self.draws.clone(),
            }),
            box_feature,
        }))
    }
}

#[derive(Clone)]
struct GameShared {
    resources: GameResources,
    snapshots: FrameSnapshotHandle,
    programs: Programs,
    draws: Draws,
}

struct Frame {
    game: Arc<GameShared>,
    box_feature: Box<dyn PreparedFeature>,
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
        self.game
            .draws
            .lock()
            .unwrap()
            .push((entry, std::sync::Arc::new(draw)));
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
        self.box_feature.prepare(context)?;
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
        if context.entry == BOX_ENTRY {
            return self.box_feature.draw(context, pass);
        }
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

/// The exact half-float bits of `value`, so a comparison against a known input can be exact.
pub fn f32_to_half(value: f32) -> u16 {
    let bits = value.to_bits();
    let sign = ((bits >> 16) & 0x8000) as u16;
    let exponent = i32::try_from((bits >> 23) & 0xff).expect("8-bit exponent");
    let mantissa = bits & 0x007f_ffff;
    if exponent == 0xff {
        return sign | 0x7c00 | if mantissa != 0 { 0x200 } else { 0 };
    }
    if exponent == 0 {
        // Subnormal f32 values are far below the half range used by these tests.
        return sign;
    }
    let half_exp = exponent - 112;
    if half_exp >= 31 {
        return sign | 0x7c00;
    }
    if half_exp <= 0 {
        if half_exp < -10 {
            return sign;
        }
        let shifted = (mantissa | 0x0080_0000) >> (14 - half_exp);
        return sign | u16::try_from(shifted).expect("half subnormal");
    }
    let rounded =
        if mantissa & 0x1fff > 0x1000 || (mantissa & 0x1fff == 0x1000 && mantissa & 0x2000 != 0) {
            (mantissa >> 13) + 1
        } else {
            mantissa >> 13
        };
    sign | (u16::try_from(half_exp).expect("positive half exponent") << 10)
        | (u16::try_from(rounded).expect("rounded mantissa") & 0x3ff)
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
