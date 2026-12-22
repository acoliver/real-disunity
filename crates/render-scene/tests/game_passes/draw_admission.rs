//! Real draws that exercise the prepared-draw texture admission boundary.
use super::common::{array_binding, texture_binding};
use super::fixture::{self, Rig};
use std::ops::Range;
use std::sync::{Arc, Mutex};
use worldrunner_render_post::contracts::TextureRange;
use worldrunner_render_post::{
    FrameError, FrameFeature, GamePlace, PassEntry, PassSlot, PrepareContext, ResourceRef,
};
use worldrunner_render_program::binding::{EngineSemantic, ResourceLayout};
use worldrunner_render_program::module::{
    StageDeclarations, StageKind, StageModule, StageProgram, StageSource,
};
use worldrunner_render_program::runtime::Import;
use worldrunner_render_scene::compositor::{
    ColorOutput, GameBuild, GameDraw, GameFeatureFactory, GamePassSpec, GamePasses, GameTargets,
    GameTextureDeclaration, TargetDeclaration, TargetExtent,
};
use worldrunner_render_scene::wgpu;

const FEATURE: &str = "draw admission";
const SEMANTIC: &str = "admission.texture";
const TARGET: &str = "admission.target";
const WGSL: &str = "
@group(0) @binding(0) var source: texture_2d<f32>;
@vertex fn vs(@builtin(vertex_index) i: u32) -> @builtin(position) vec4<f32> {
    let p = array<vec2<f32>, 3>(vec2<f32>(-1.0, -1.0), vec2<f32>(3.0, -1.0), vec2<f32>(-1.0, 3.0));
    return vec4<f32>(p[i], 0.0, 1.0);
}
@fragment fn fs() -> @location(0) vec4<f32> {
    return textureLoad(source, vec2<i32>(0, 0), 0);
}";

const ARRAY_WGSL: &str = "
@group(0) @binding(0) var source: texture_2d_array<f32>;
@vertex fn vs(@builtin(vertex_index) i: u32) -> @builtin(position) vec4<f32> {
    let p = array<vec2<f32>, 3>(vec2<f32>(-1.0, -1.0), vec2<f32>(3.0, -1.0), vec2<f32>(-1.0, 3.0));
    return vec4<f32>(p[i], 0.0, 1.0);
}
@fragment fn fs() -> @location(0) vec4<f32> {
    return textureLoad(source, vec2<i32>(0, 0), 0, 0);
}";

#[derive(Clone)]
enum Lending {
    Base,
    Resident,
    Target,
    Missing,
    Range {
        mapped: Vec<ResourceRef>,
        reads: Vec<ResourceRef>,
        view_mips: Range<u32>,
        view_layers: Range<u32>,
        array: bool,
        read_all_mips: bool,
    },
}

struct AdmissionGame {
    lending: Arc<Mutex<Lending>>,
}

impl GameFeatureFactory for AdmissionGame {
    fn name(&self) -> &'static str {
        FEATURE
    }

    fn targets(&self) -> Vec<TargetDeclaration> {
        vec![
            TargetDeclaration::new(
                TARGET,
                wgpu::TextureFormat::Rgba8Unorm,
                TargetExtent::Fixed([4, 4]),
            )
            .layers(2)
            .mips(3)
            .persistent(),
        ]
    }

    fn build(&self, build: &GameBuild<'_>) -> Result<Box<dyn FrameFeature>, FrameError> {
        let declaration = GameTextureDeclaration {
            label: "admission resident",
            format: wgpu::TextureFormat::Rgba8Unorm,
            size: [1, 1, 1],
            dimension: wgpu::TextureViewDimension::D2,
            mip_levels: 1,
            texels: Some(&[255, 0, 0, 255]),
        };
        let resident = build
            .resources
            .declare_texture(&declaration)
            .map_err(|error| FrameError::FeaturePreparation {
                feature: FEATURE,
                reason: error.to_string(),
            })?;
        let runtime = build.resources.runtime();
        let array = matches!(
            *self.lending.lock().unwrap(),
            Lending::Range { array: true, .. }
        );
        let binding = if array {
            array_binding(0, SEMANTIC)
        } else {
            texture_binding(
                0,
                SEMANTIC,
                wgpu::TextureSampleType::Float { filterable: false },
            )
        };
        let external_layout = ResourceLayout::new(vec![binding]);
        let layout = runtime
            .external_set(external_layout.clone())
            .map_err(|error| FrameError::FeaturePreparation {
                feature: FEATURE,
                reason: error.to_string(),
            })?;
        let producer_external = ResourceLayout::new(vec![texture_binding(
            0,
            SEMANTIC,
            wgpu::TextureSampleType::Float { filterable: false },
        )]);
        let producer_layout = runtime
            .external_set(producer_external.clone())
            .map_err(|error| FrameError::FeaturePreparation {
                feature: FEATURE,
                reason: error.to_string(),
            })?;
        let producer_vertex = stage("vs", StageKind::Vertex, WGSL, StageDeclarations::default());
        let producer_fragment = stage(
            "fs",
            StageKind::Fragment,
            WGSL,
            StageDeclarations {
                resources: producer_external,
                constants: Vec::new(),
            },
        );
        let producer_program = runtime
            .graphics_program_in(
                &producer_vertex,
                &producer_fragment,
                std::slice::from_ref(&producer_layout),
            )
            .map_err(|error| FrameError::FeaturePreparation {
                feature: FEATURE,
                reason: error.to_string(),
            })?;
        let source = if array { ARRAY_WGSL } else { WGSL };
        let vertex = stage(
            "vs",
            StageKind::Vertex,
            source,
            StageDeclarations::default(),
        );
        let fragment = stage(
            "fs",
            StageKind::Fragment,
            source,
            StageDeclarations {
                resources: external_layout,
                constants: Vec::new(),
            },
        );
        let program = runtime
            .graphics_program_in(&vertex, &fragment, std::slice::from_ref(&layout))
            .map_err(|error| FrameError::FeaturePreparation {
                feature: FEATURE,
                reason: error.to_string(),
            })?;
        drop(runtime);
        let base = build
            .resources
            .import_texture(EngineSemantic::named(SEMANTIC), resident)
            .map_err(|error| FrameError::FeaturePreparation {
                feature: FEATURE,
                reason: error.to_string(),
            })?;
        let base_imports = if matches!(*self.lending.lock().unwrap(), Lending::Missing) {
            Vec::new()
        } else {
            vec![base]
        };
        let mut draw = GameDraw::fullscreen(
            FEATURE,
            build.resources.clone(),
            program,
            layout,
            base_imports,
        )?;
        let producer_base = build
            .resources
            .import_texture(EngineSemantic::named(SEMANTIC), resident)
            .map_err(|error| FrameError::FeaturePreparation {
                feature: FEATURE,
                reason: error.to_string(),
            })?;
        let mut producer_draw = GameDraw::fullscreen(
            FEATURE,
            build.resources.clone(),
            producer_program,
            producer_layout,
            vec![producer_base],
        )?;
        let mapped = match &*self.lending.lock().unwrap() {
            Lending::Range { mapped, .. } => mapped.clone(),
            Lending::Missing => vec![target_cell(0, 0)],
            _ => Vec::new(),
        };
        if !mapped.is_empty() {
            draw = draw.reading(
                mapped
                    .iter()
                    .map(|resource| (EngineSemantic::named(SEMANTIC), *resource))
                    .collect(),
            )?;
        }
        let resources = build.resources.clone();
        let targets = build.targets.clone();
        let lending = self.lending.clone();
        let range_case = matches!(*self.lending.lock().unwrap(), Lending::Range { .. });
        let reader_occurrence = if range_case { 10 } else { 0 };
        let mut specs = Vec::new();
        if range_case {
            for layer in 0..2 {
                for mip in 0..3 {
                    specs.push(
                        GamePassSpec::new(GamePlace::BeforePost, layer * 3 + mip)
                            .writing([ColorOutput::Target(target_cell(layer, mip))]),
                    );
                }
            }
        }
        let reader = match &*self.lending.lock().unwrap() {
            Lending::Range {
                reads,
                read_all_mips,
                ..
            } => {
                let mut pass = GamePassSpec::new(GamePlace::BeforePost, reader_occurrence)
                    .writing([ColorOutput::Frame]);
                if *read_all_mips {
                    pass = pass.reading(reads.iter().copied());
                } else {
                    pass = pass.reading_mips(reads.iter().copied());
                }
                pass
            }
            _ => GamePassSpec::new(GamePlace::BeforePost, reader_occurrence)
                .writing([ColorOutput::Frame]),
        };
        specs.push(reader);
        let mut cached_views: Vec<(Range<u32>, Range<u32>, bool, Import)> = Vec::new();
        Ok(
            build.draw_feature(specs, move |context: &mut PrepareContext<'_>| {
                let mut ready = Vec::new();
                if range_case {
                    for layer in 0..2 {
                        for mip in 0..3 {
                            let entry = PassEntry::nth(
                                PassSlot::Game(GamePlace::BeforePost),
                                layer * 3 + mip,
                            );
                            let target = worldrunner_render_scene::compositor::PassTarget::of(
                                context, entry,
                            )?;
                            let state = target.render_state(
                                worldrunner_render_program::state::RasterState {
                                    cull: None,
                                    front_face: wgpu::FrontFace::Ccw,
                                    alpha_to_coverage: false,
                                },
                            );
                            ready.push(producer_draw.prepare(context, entry, &state, &[])?);
                        }
                    }
                }
                let imports = match &*lending.lock().unwrap() {
                    Lending::Base | Lending::Missing => Vec::new(),
                    Lending::Resident => vec![
                        resources
                            .import_texture(EngineSemantic::named(SEMANTIC), resident)
                            .map_err(|error| FrameError::FeaturePreparation {
                                feature: FEATURE,
                                reason: error.to_string(),
                            })?,
                    ],
                    Lending::Target => {
                        let texture = targets.texture(TARGET)?;
                        let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
                        vec![Import::texture(
                            EngineSemantic::named(SEMANTIC),
                            texture,
                            view,
                        )]
                    }
                    Lending::Range {
                        view_mips,
                        view_layers,
                        array,
                        ..
                    } => {
                        let cached = cached_views.iter().find(|(mips, layers, dimension, _)| {
                            mips == view_mips && layers == view_layers && dimension == array
                        });
                        if let Some((_, _, _, import)) = cached {
                            vec![import.clone()]
                        } else {
                            let import = target_import(
                                &targets,
                                view_mips.clone(),
                                view_layers.clone(),
                                *array,
                            )?;
                            cached_views.push((
                                view_mips.clone(),
                                view_layers.clone(),
                                *array,
                                import.clone(),
                            ));
                            vec![import]
                        }
                    }
                };
                let entry =
                    PassEntry::nth(PassSlot::Game(GamePlace::BeforePost), reader_occurrence);
                let target = worldrunner_render_scene::compositor::PassTarget::of(context, entry)?;
                let state = target.render_state(worldrunner_render_program::state::RasterState {
                    cull: None,
                    front_face: wgpu::FrontFace::Ccw,
                    alpha_to_coverage: false,
                });
                ready.push(draw.prepare(context, entry, &state, &imports)?);
                Ok(ready)
            }),
        )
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
    PassEntry::nth(PassSlot::Game(GamePlace::BeforePost), occurrence)
}

fn target_cell(layer: u32, mip: u32) -> ResourceRef {
    TargetDeclaration::new(
        TARGET,
        wgpu::TextureFormat::Rgba8Unorm,
        TargetExtent::Fixed([4, 4]),
    )
    .mip(layer, mip)
}

fn range_case(
    mapped: Vec<ResourceRef>,
    reads: Vec<ResourceRef>,
    view_mips: Range<u32>,
    view_layers: Range<u32>,
    array: bool,
    read_all_mips: bool,
) -> Lending {
    Lending::Range {
        mapped,
        reads,
        view_mips,
        view_layers,
        array,
        read_all_mips,
    }
}

fn center(pixels: &[[u8; 4]]) -> [u8; 4] {
    pixels[(fixture::SIZE[1] / 2 * fixture::SIZE[0] + fixture::SIZE[0] / 2) as usize]
}

fn assert_refusal(result: Result<Vec<[u8; 4]>, FrameError>, expected: &str) {
    match result {
        Err(FrameError::FeaturePreparation { feature, reason }) => {
            assert_eq!(feature, FEATURE);
            assert_eq!(reason, expected);
        }
        Err(error) => panic!("unexpected error: {error}"),
        Ok(_) => panic!("expected the game draw admission refusal"),
    }
}

fn target_import(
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
    let case = range_case(
        vec![target_cell(0, 0), target_cell(1, 0)],
        vec![target_cell(0, 0), target_cell(1, 0)],
        0..3,
        0..2,
        true,
        true,
    );
    assert_eq!(center(&render(case).unwrap()), [255, 0, 0, 255]);
}

#[test]
fn diagonal_mip_layer_lending_is_refused() {
    let case = range_case(
        vec![target_cell(0, 0), target_cell(1, 1)],
        vec![target_cell(0, 0), target_cell(1, 1)],
        0..2,
        0..2,
        true,
        false,
    );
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
    let case = range_case(
        vec![target_cell(0, 0)],
        vec![target_cell(0, 0), target_cell(0, 2)],
        0..3,
        0..1,
        false,
        false,
    );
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
    let partial = range_case(mapped.clone(), reads.clone(), 0..1, 0..1, false, false);
    assert_refusal(
        render(partial),
        &format!(
            "pass {}: external texture binding {SEMANTIC} does not match its declared sampled read",
            reader_entry(10)
        ),
    );
    let complete = range_case(mapped, reads, 0..2, 0..1, false, false);
    assert_eq!(center(&render(complete).unwrap()), [255, 0, 0, 255]);
}

#[test]
fn mapped_layer_the_pass_does_not_read_is_refused() {
    let case = range_case(
        vec![target_cell(0, 0), target_cell(1, 0)],
        vec![target_cell(0, 0)],
        0..3,
        0..1,
        false,
        true,
    );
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
