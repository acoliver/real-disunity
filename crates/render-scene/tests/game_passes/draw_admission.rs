//! Real draws that exercise the prepared-draw texture admission boundary.
use super::common::FixedPassSourceExt;
use super::common::{array_binding, texture_binding};
use super::fixture::{self, Rig};
use std::ops::Range;
use std::sync::{Arc, Mutex};
use worldrunner_render_post::contracts::TextureRange;
use worldrunner_render_post::{
    FrameError, FrameFeature, PassEntry, PassSlot, PrepareContext, ResourceRef,
};
use worldrunner_render_program::binding::{EngineSemantic, ResourceLayout};
use worldrunner_render_program::module::{
    StageDeclarations, StageKind, StageModule, StageProgram, StageSource,
};
use worldrunner_render_program::runtime::Import;
use worldrunner_render_scene::compositor::{
    ColorOutput, GameBuild, GameDraw, GameFeatureFactory, GamePassSpec, GamePasses, GameTargets,
    GameTexture, GameTextureDeclaration, TargetDeclaration, TargetExtent,
};
use worldrunner_render_scene::wgpu;

pub(super) const FEATURE: &str = "draw admission";
pub(super) const SEMANTIC: &str = "admission.texture";
const TARGET: &str = "admission.target";
pub(super) const WGSL: &str = "
@group(0) @binding(0) var source: texture_2d<f32>;
@vertex fn vs(@builtin(vertex_index) i: u32) -> @builtin(position) vec4<f32> {
    let p = array<vec2<f32>, 3>(vec2<f32>(-1.0, -1.0), vec2<f32>(3.0, -1.0), vec2<f32>(-1.0, 3.0));
    return vec4<f32>(p[i], 0.0, 1.0);
}
@fragment fn fs(@builtin(position) position: vec4<f32>) -> @location(0) vec4<f32> {
    if position.x < HALF_WIDTH { return textureLoad(source, vec2<i32>(0, 0), 0); }
    return textureLoad(source, vec2<i32>(0, 0), textureNumLevels(source) - 1);
}";

const ARRAY_WGSL: &str = "
@group(0) @binding(0) var source: texture_2d_array<f32>;
@vertex fn vs(@builtin(vertex_index) i: u32) -> @builtin(position) vec4<f32> {
    let p = array<vec2<f32>, 3>(vec2<f32>(-1.0, -1.0), vec2<f32>(3.0, -1.0), vec2<f32>(-1.0, 3.0));
    return vec4<f32>(p[i], 0.0, 1.0);
}
@fragment fn fs(@builtin(position) position: vec4<f32>) -> @location(0) vec4<f32> {
    if position.x < HALF_WIDTH { return textureLoad(source, vec2<i32>(0, 0), 0, 0); }
    return textureLoad(source, vec2<i32>(0, 0), textureNumLayers(source) - 1, textureNumLevels(source) - 1);
}";

#[derive(Clone)]
enum Lending {
    Base,
    Resident,
    Target,
    Missing,
    Range(RangeLending),
}

#[derive(Clone)]
struct RangeLending {
    mapped: Vec<ResourceRef>,
    reads: Vec<ResourceRef>,
    view_mips: Range<u32>,
    view_layers: Range<u32>,
    array: bool,
    read_all_mips: bool,
}

struct AdmissionGame {
    lending: Arc<Mutex<Lending>>,
}

impl GameFeatureFactory for AdmissionGame {
    fn name(&self) -> &'static str {
        FEATURE
    }

    fn targets(&self, _frame: &worldrunner_render_post::FrameConfig) -> Vec<TargetDeclaration> {
        vec![target_declaration()]
    }

    fn build(&self, build: &GameBuild<'_>) -> Result<Box<dyn FrameFeature>, FrameError> {
        let lending = self.lending.lock().unwrap().clone();
        let resident = resident_texture(build, "admission resident", [255, 0, 0, 255])?;
        let array = matches!(lending, Lending::Range(RangeLending { array: true, .. }));
        let source = if array { ARRAY_WGSL } else { WGSL };
        let producer = fullscreen_draw(
            build,
            float_binding(),
            WGSL,
            vec![resident_import(&build.resources, resident)?],
        )?;
        let reader_imports = if matches!(lending, Lending::Missing) {
            Vec::new()
        } else {
            vec![resident_import(&build.resources, resident)?]
        };
        let mut reader = fullscreen_draw(
            build,
            if array {
                array_binding(0, SEMANTIC)
            } else {
                float_binding()
            },
            source,
            reader_imports,
        )?;
        let mapped = mapped_cells_of(&lending);
        if !mapped.is_empty() {
            reader = reader.reading(
                mapped
                    .iter()
                    .map(|resource| (EngineSemantic::named(SEMANTIC), *resource))
                    .collect(),
            )?;
        }
        let cells = cell_imports(build, matches!(lending, Lending::Range(_)))?;
        let mut specs = producer_specs_if(&lending);
        specs.push(reader_spec(&lending));
        let mut frame = AdmissionFrame {
            reader,
            producer,
            cells,
            resident,
            resources: build.resources.clone(),
            targets: build.targets.clone(),
            lending: self.lending.clone(),
            cached_views: Vec::new(),
            reader_occurrence: reader_occurrence(&lending),
        };
        Ok(build.fixed_game_pass_source(specs, move |context| frame.prepare(context)))
    }
}

struct AdmissionFrame {
    reader: GameDraw,
    producer: GameDraw,
    cells: Vec<Import>,
    resident: GameTexture,
    resources: worldrunner_render_scene::compositor::GameResources,
    targets: GameTargets,
    lending: Arc<Mutex<Lending>>,
    cached_views: Vec<(Range<u32>, Range<u32>, bool, Import)>,
    reader_occurrence: u32,
}

impl AdmissionFrame {
    fn prepare(
        &mut self,
        context: &mut PrepareContext<'_>,
    ) -> Result<Vec<worldrunner_render_scene::compositor::ReadyDraw>, FrameError> {
        let lending = self.lending.lock().unwrap().clone();
        let mut ready = Vec::new();
        if matches!(lending, Lending::Range(_)) {
            for layer in 0..2 {
                for mip in 0..3 {
                    let index = (layer * 3 + mip) as usize;
                    let entry =
                        PassEntry::new(PassSlot::Game(worldrunner_render_post::GamePassId {
                            feature: worldrunner_render_post::GameFeatureId::new("draw-admission"),
                            pass: "draw",
                            index: layer * 3 + mip,
                        }));
                    ready.push(prepare_at(
                        context,
                        &mut self.producer,
                        entry,
                        &[self.cells[index].clone()],
                    )?);
                }
            }
        }
        let imports = self.imports(&lending)?;
        let entry = PassEntry::new(PassSlot::Game(worldrunner_render_post::GamePassId {
            feature: worldrunner_render_post::GameFeatureId::new("draw-admission"),
            pass: "draw",
            index: self.reader_occurrence,
        }));
        ready.push(prepare_at(context, &mut self.reader, entry, &imports)?);
        Ok(ready)
    }

    fn imports(&mut self, lending: &Lending) -> Result<Vec<Import>, FrameError> {
        match lending {
            Lending::Base | Lending::Missing => Ok(Vec::new()),
            Lending::Resident => Ok(vec![resident_import(&self.resources, self.resident)?]),
            Lending::Target => {
                let texture = self.targets.texture(TARGET)?;
                let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
                Ok(vec![Import::texture(
                    EngineSemantic::named(SEMANTIC),
                    texture,
                    view,
                )])
            }
            Lending::Range(range) => Ok(vec![self.range_import(range)?]),
        }
    }

    fn range_import(&mut self, range: &RangeLending) -> Result<Import, FrameError> {
        if let Some((_, _, _, import)) =
            self.cached_views.iter().find(|(mips, layers, array, _)| {
                mips == &range.view_mips && layers == &range.view_layers && array == &range.array
            })
        {
            return Ok(import.clone());
        }
        let import = target_import(
            &self.targets,
            range.view_mips.clone(),
            range.view_layers.clone(),
            range.array,
        )?;
        self.cached_views.push((
            range.view_mips.clone(),
            range.view_layers.clone(),
            range.array,
            import.clone(),
        ));
        Ok(import)
    }
}

fn shader_source(source: &str) -> String {
    format!(
        "const HALF_WIDTH: f32 = {}.0 / 2.0;\n{source}",
        fixture::SIZE[0]
    )
}

fn refused(error: impl std::fmt::Display) -> FrameError {
    FrameError::FeaturePreparation {
        feature: FEATURE,
        reason: error.to_string(),
    }
}

pub(super) fn float_binding() -> worldrunner_render_program::binding::ResourceBinding {
    texture_binding(
        0,
        SEMANTIC,
        wgpu::TextureSampleType::Float { filterable: false },
    )
}

pub(super) fn resident_texture(
    build: &GameBuild<'_>,
    label: &'static str,
    colour: [u8; 4],
) -> Result<GameTexture, FrameError> {
    let declaration = GameTextureDeclaration {
        label,
        format: wgpu::TextureFormat::Rgba8Unorm,
        size: [1, 1, 1],
        dimension: wgpu::TextureViewDimension::D2,
        mip_levels: 1,
        texels: Some(&colour),
    };
    build
        .resources
        .declare_texture(&declaration)
        .map_err(refused)
}

fn cell_imports(build: &GameBuild<'_>, needed: bool) -> Result<Vec<Import>, FrameError> {
    if !needed {
        return Ok(Vec::new());
    }
    (0..2)
        .flat_map(|layer| (0..3).map(move |mip| (layer, mip)))
        .map(|(layer, mip)| {
            resident_texture(build, "admission cell", cell_colour(layer, mip))
                .and_then(|resource| resident_import(&build.resources, resource))
        })
        .collect()
}

pub(super) fn resident_import(
    resources: &worldrunner_render_scene::compositor::GameResources,
    resource: GameTexture,
) -> Result<Import, FrameError> {
    resources
        .import_texture(EngineSemantic::named(SEMANTIC), resource)
        .map_err(refused)
}

fn reader_occurrence(lending: &Lending) -> u32 {
    if matches!(lending, Lending::Range(_)) {
        10
    } else {
        0
    }
}

pub(super) fn fullscreen_draw(
    build: &GameBuild<'_>,
    binding: worldrunner_render_program::binding::ResourceBinding,
    source: &str,
    base: Vec<Import>,
) -> Result<GameDraw, FrameError> {
    let external = ResourceLayout::new(vec![binding]);
    let source = shader_source(source);
    let (layout, program) = {
        let runtime = build.resources.runtime();
        let layout = runtime.external_set(external.clone()).map_err(refused)?;
        let vertex = stage(
            "vs",
            StageKind::Vertex,
            &source,
            StageDeclarations::default(),
        );
        let fragment = stage(
            "fs",
            StageKind::Fragment,
            &source,
            StageDeclarations {
                resources: external,
                constants: Vec::new(),
            },
        );
        let program = runtime
            .graphics_program_in(&vertex, &fragment, std::slice::from_ref(&layout))
            .map_err(refused)?;
        (layout, program)
    };
    GameDraw::fullscreen(FEATURE, build.resources.clone(), program, layout, base)
}

fn producer_specs() -> Vec<GamePassSpec> {
    (0..2)
        .flat_map(|layer| (0..3).map(move |mip| (layer, mip)))
        .map(|(layer, mip)| {
            GamePassSpec::new(worldrunner_render_post::GamePassId {
                feature: worldrunner_render_post::GameFeatureId::new("draw-admission"),
                pass: "draw",
                index: layer * 3 + mip,
            })
            .at(worldrunner_render_post::FrameState::Final)
            .writing([ColorOutput::Target(target_cell(layer, mip))])
        })
        .collect()
}

fn producer_specs_if(lending: &Lending) -> Vec<GamePassSpec> {
    if matches!(lending, Lending::Range(_)) {
        producer_specs()
    } else {
        Vec::new()
    }
}

fn reader_spec(lending: &Lending) -> GamePassSpec {
    let mut pass = GamePassSpec::new(worldrunner_render_post::GamePassId {
        feature: worldrunner_render_post::GameFeatureId::new("draw-admission"),
        pass: "draw",
        index: reader_occurrence(lending),
    })
    .at(worldrunner_render_post::FrameState::Final)
    .writing([ColorOutput::Frame]);
    if let Lending::Range(RangeLending {
        reads,
        read_all_mips,
        ..
    }) = lending
    {
        pass = if *read_all_mips {
            pass.reading(reads.iter().copied())
        } else {
            pass.reading_mips(reads.iter().copied())
        };
    }
    pass
}

fn mapped_cells_of(lending: &Lending) -> Vec<ResourceRef> {
    match lending {
        Lending::Range(RangeLending { mapped, .. }) => mapped.clone(),
        Lending::Missing => vec![target_cell(0, 0)],
        _ => Vec::new(),
    }
}

pub(super) fn prepare_at(
    context: &mut PrepareContext<'_>,
    draw: &mut GameDraw,
    entry: PassEntry,
    imports: &[Import],
) -> Result<worldrunner_render_scene::compositor::ReadyDraw, FrameError> {
    let target = worldrunner_render_scene::compositor::PassTarget::of(context, entry)?;
    let state = target.render_state(worldrunner_render_program::state::RasterState {
        cull: None,
        front_face: wgpu::FrontFace::Ccw,
        alpha_to_coverage: false,
    });
    draw.prepare(context, entry, &state, imports)
}

fn cell_colour(layer: u32, mip: u32) -> [u8; 4] {
    match (layer, mip) {
        (0, 0) => [255, 0, 0, 255],
        (0, 1) => [0, 255, 0, 255],
        (0, 2) => [0, 0, 255, 255],
        (1, 0) => [255, 255, 0, 255],
        (1, 1) => [255, 0, 255, 255],
        (1, 2) => [0, 255, 255, 255],
        _ => panic!("invalid target cell ({layer}, {mip})"),
    }
}

fn stage(
    entry: &str,
    kind: StageKind,
    source: &str,
    declarations: StageDeclarations,
) -> StageProgram {
    StageProgram::new(
        StageModule {
            source: StageSource::Wgsl(Arc::from(source)),
            entry_point: entry.to_owned(),
            kind,
        },
        declarations,
    )
    .unwrap()
}

fn render(lending: Lending) -> Result<Vec<[u8; 4]>, FrameError> {
    let _session = worldrunner_render_scene::test_support::SceneTestSession::acquire();
    let scene = fixture::quad_scene();
    let factory = Arc::new(AdmissionGame {
        lending: Arc::new(Mutex::new(lending)),
    });
    let mut rig = Rig::new(&scene, fixture::SIZE, |settings| {
        settings.game_passes = GamePasses::new().with(factory);
    });
    rig.render()
}

fn reader_entry(occurrence: u32) -> PassEntry {
    PassEntry::new(PassSlot::Game(worldrunner_render_post::GamePassId {
        feature: worldrunner_render_post::GameFeatureId::new("draw-admission"),
        pass: "draw",
        index: occurrence,
    }))
}

pub(super) fn target_cell(layer: u32, mip: u32) -> ResourceRef {
    target_declaration().mip(layer, mip)
}

pub(super) fn target_declaration() -> TargetDeclaration {
    TargetDeclaration::new(
        TARGET,
        wgpu::TextureFormat::Rgba8Unorm,
        TargetExtent::Fixed([4, 4]),
    )
    .layers(2)
    .mips(3)
    .persistent()
}

pub(super) fn center(pixels: &[[u8; 4]]) -> [u8; 4] {
    pixels[(fixture::SIZE[1] / 2 * fixture::SIZE[0] + fixture::SIZE[0] / 2) as usize]
}

fn halves(pixels: &[[u8; 4]]) -> ([u8; 4], [u8; 4]) {
    let row = (fixture::SIZE[1] / 2 * fixture::SIZE[0]) as usize;
    let quarter = (fixture::SIZE[0] / 4) as usize;
    let three_quarters = (fixture::SIZE[0] * 3 / 4) as usize;
    (pixels[row + quarter], pixels[row + three_quarters])
}

pub(super) fn assert_refusal(result: Result<Vec<[u8; 4]>, FrameError>, expected: &str) {
    match result {
        Err(FrameError::FeaturePreparation { feature, reason }) => {
            assert_eq!(feature, FEATURE);
            assert_eq!(reason, expected);
        }
        Err(error) => panic!("unexpected error: {error}"),
        Ok(_) => panic!("expected the game draw admission refusal"),
    }
}

pub(super) fn target_import(
    targets: &GameTargets,
    mips: Range<u32>,
    layers: Range<u32>,
    array: bool,
) -> Result<Import, FrameError> {
    let dimension = if array {
        wgpu::TextureViewDimension::D2Array
    } else {
        wgpu::TextureViewDimension::D2
    };
    let texture = targets.texture(TARGET)?;
    let view = texture.create_view(&wgpu::TextureViewDescriptor {
        dimension: Some(dimension),
        base_mip_level: mips.start,
        mip_level_count: Some(mips.end - mips.start),
        base_array_layer: layers.start,
        array_layer_count: Some(layers.end - layers.start),
        ..Default::default()
    });
    Ok(Import::texture_range(
        EngineSemantic::named(SEMANTIC),
        texture,
        view,
        dimension,
        TextureRange {
            mips,
            layers,
            aspect: wgpu::TextureAspect::All,
        },
    ))
}

#[test]
fn complete_two_layer_array_draws() {
    let case = Lending::Range(RangeLending {
        mapped: vec![target_cell(0, 0), target_cell(1, 0)],
        reads: vec![target_cell(0, 0), target_cell(1, 0)],
        view_mips: 0..3,
        view_layers: 0..2,
        array: true,
        read_all_mips: true,
    });
    assert_eq!(
        halves(&render(case).unwrap()),
        ([255, 0, 0, 255], [0, 255, 255, 255])
    );
}

#[test]
fn diagonal_mip_layer_lending_is_refused() {
    let case = Lending::Range(RangeLending {
        mapped: vec![target_cell(0, 0), target_cell(1, 1)],
        reads: vec![target_cell(0, 0), target_cell(1, 1)],
        view_mips: 0..2,
        view_layers: 0..2,
        array: true,
        read_all_mips: false,
    });
    assert_refusal(
        render(case),
        &format!(
            "pass {}: external texture binding {SEMANTIC} does not match its declared sampled read",
            reader_entry(10)
        ),
    );
}

#[test]
fn missing_middle_mip_is_refused() {
    let case = Lending::Range(RangeLending {
        mapped: vec![target_cell(0, 0)],
        reads: vec![target_cell(0, 0), target_cell(0, 2)],
        view_mips: 0..3,
        view_layers: 0..1,
        array: false,
        read_all_mips: false,
    });
    assert_refusal(
        render(case),
        &format!(
            "pass {}: external texture binding {SEMANTIC} does not match its declared sampled read",
            reader_entry(10)
        ),
    );
}

#[test]
fn mapped_layer_requires_its_full_mip_range() {
    let mapped = vec![target_cell(0, 0)];
    let reads = vec![target_cell(0, 0), target_cell(0, 1)];
    let partial = Lending::Range(RangeLending {
        mapped: mapped.clone(),
        reads: reads.clone(),
        view_mips: 0..1,
        view_layers: 0..1,
        array: false,
        read_all_mips: false,
    });
    assert_refusal(
        render(partial),
        &format!(
            "pass {}: external texture binding {SEMANTIC} does not match its declared sampled read",
            reader_entry(10)
        ),
    );
    let complete = Lending::Range(RangeLending {
        mapped,
        reads,
        view_mips: 0..2,
        view_layers: 0..1,
        array: false,
        read_all_mips: false,
    });
    assert_eq!(
        halves(&render(complete).unwrap()),
        ([255, 0, 0, 255], [0, 255, 0, 255])
    );
}

#[test]
fn mapped_layer_the_pass_does_not_read_is_refused() {
    let case = Lending::Range(RangeLending {
        mapped: vec![target_cell(0, 0), target_cell(1, 0)],
        reads: vec![target_cell(0, 0)],
        view_mips: 0..3,
        view_layers: 0..1,
        array: false,
        read_all_mips: true,
    });
    assert_refusal(
        render(case),
        &format!(
            "pass {}: external binding {SEMANTIC} names a layer the pass does not read",
            reader_entry(10)
        ),
    );
}

#[test]
fn declared_resident_texture_is_admitted_base_and_per_frame() {
    let base = render(Lending::Base).unwrap();
    let per_frame = render(Lending::Resident).unwrap();
    assert_eq!(center(&base), [255, 0, 0, 255]);
    assert_eq!(center(&per_frame), [255, 0, 0, 255]);
}

#[test]
fn unmapped_current_target_texture_is_refused_even_without_target_reads() {
    assert_refusal(
        render(Lending::Target),
        &format!(
            "pass {}: external texture binding {SEMANTIC} belongs to this frame or target store and must be mapped",
            reader_entry(0)
        ),
    );
}

#[test]
fn mapped_semantic_without_effective_import_is_refused() {
    assert_refusal(
        render(Lending::Missing),
        &format!(
            "pass {}: external binding {SEMANTIC} has no effective import",
            reader_entry(0)
        ),
    );
}
