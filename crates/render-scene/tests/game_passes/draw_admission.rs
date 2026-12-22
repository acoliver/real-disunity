//! Real draws that exercise the prepared-draw texture admission boundary.
use super::common::texture_binding;
use super::fixture::{self, Rig};
use std::sync::{Arc, Mutex};
use worldrunner_render_post::{
    FrameError, FrameFeature, GamePlace, PassEntry, PassSlot, PrepareContext,
};
use worldrunner_render_program::binding::{EngineSemantic, ResourceLayout};
use worldrunner_render_program::module::{
    StageDeclarations, StageKind, StageModule, StageProgram, StageSource,
};
use worldrunner_render_program::runtime::Import;
use worldrunner_render_scene::compositor::{
    ColorOutput, GameBuild, GameDraw, GameFeatureFactory, GamePassSpec, GamePasses,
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

#[derive(Clone)]
enum Lending {
    Base,
    Resident,
    Target,
}

struct AdmissionGame {
    lending: Arc<Mutex<Lending>>,
}

impl GameFeatureFactory for AdmissionGame {
    fn name(&self) -> &'static str {
        FEATURE
    }

    fn targets(&self) -> Vec<TargetDeclaration> {
        vec![TargetDeclaration::new(
            TARGET,
            wgpu::TextureFormat::Rgba8Unorm,
            TargetExtent::Fixed([4, 4]),
        )]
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
        let binding = texture_binding(
            0,
            SEMANTIC,
            wgpu::TextureSampleType::Float { filterable: false },
        );
        let external_layout = ResourceLayout::new(vec![binding]);
        let layout = runtime
            .external_set(external_layout.clone())
            .map_err(|error| FrameError::FeaturePreparation {
                feature: FEATURE,
                reason: error.to_string(),
            })?;
        let vertex = stage("vs", StageKind::Vertex, WGSL, StageDeclarations::default());
        let fragment = stage(
            "fs",
            StageKind::Fragment,
            WGSL,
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
        let mut draw = GameDraw::fullscreen(
            FEATURE,
            build.resources.clone(),
            program,
            layout,
            vec![base],
        )?;
        let resources = build.resources.clone();
        let targets = build.targets.clone();
        let lending = self.lending.clone();
        let pass = GamePassSpec::new(GamePlace::BeforePost, 0).writing([ColorOutput::Frame]);
        Ok(
            build.draw_feature(vec![pass], move |context: &mut PrepareContext<'_>| {
                let imports = match *lending.lock().unwrap() {
                    Lending::Base => Vec::new(),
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
                };
                let entry = PassEntry::new(PassSlot::Game(GamePlace::BeforePost));
                let target = worldrunner_render_scene::compositor::PassTarget::of(context, entry)?;
                let state = target.render_state(worldrunner_render_program::state::RasterState {
                    cull: None,
                    front_face: wgpu::FrontFace::Ccw,
                    alpha_to_coverage: false,
                });
                draw.prepare(context, entry, &state, &imports)
                    .map(|ready| vec![ready])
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

fn center(pixels: &[[u8; 4]]) -> [u8; 4] {
    pixels[(fixture::SIZE[1] / 2 * fixture::SIZE[0] + fixture::SIZE[0] / 2) as usize]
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
    let error = render(Lending::Target).unwrap_err();
    assert!(matches!(error,
        FrameError::FeaturePreparation { feature: FEATURE, reason }
            if reason == format!("pass {}: external texture binding {SEMANTIC} belongs to this frame or target store and must be mapped", PassEntry::new(PassSlot::Game(GamePlace::BeforePost)))
    ));
}
