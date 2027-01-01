//! Refusal boundaries for imports handed to real game draws.
use super::common::FixedPassSourceExt;
use super::draw_admission as shared;
use super::fixture::{self, Rig};
use std::sync::{Arc, Mutex};
use worldrunner_render_post::{
    FrameError, FrameFeature, PassEntry, PassSlot, PrepareContext, ResourceRef,
};
use worldrunner_render_program::binding::EngineSemantic;
use worldrunner_render_program::binding::{
    BindingAddress, BindingSource, ResourceBinding, ResourceKind,
};
use worldrunner_render_program::runtime::Import;
use worldrunner_render_scene::compositor::{
    ColorOutput, DepthAccess, GameBuild, GameDraw, GameFeatureFactory, GamePassSpec, GameResources,
    GameTargets, GameTexture, TargetDeclaration,
};
use worldrunner_render_scene::wgpu;

// Reinhard maps linear 0.75 to sRGB byte 175.
const REINHARD_075_SRGB: u8 = 175;
const STORAGE_WGSL: &str = "
@group(0) @binding(0) var output_image: texture_storage_2d<rgba8unorm, write>;
@vertex fn vs(@builtin(vertex_index) i: u32) -> @builtin(position) vec4<f32> {
    let p = array<vec2<f32>, 3>(
        vec2<f32>(-1.0, -1.0),
        vec2<f32>(3.0, -1.0),
        vec2<f32>(-1.0, 3.0),
    );
    return vec4<f32>(p[i], 0.0, 1.0);
}
@fragment fn fs() { textureStore(output_image, vec2<i32>(0, 0), vec4<f32>(1.0)); }";
const DEPTH_WGSL: &str = "
@group(0) @binding(0) var source_depth: texture_depth_2d;
@vertex fn vs(@builtin(vertex_index) i: u32) -> @builtin(position) vec4<f32> {
    let p = array<vec2<f32>, 3>(
        vec2<f32>(-1.0, -1.0),
        vec2<f32>(3.0, -1.0),
        vec2<f32>(-1.0, 3.0),
    );
    return vec4<f32>(p[i], 0.0, 1.0);
}
@fragment fn fs(@builtin(position) p: vec4<f32>) -> @location(0) vec4<f32> {
    let depth = textureLoad(source_depth, vec2<i32>(p.xy), 0);
    if abs(depth - 0.49495) < 0.001 { return vec4<f32>(0.0, 0.75, 0.0, 1.0); }
    if depth == 1.0 { return vec4<f32>(0.0, 0.0, 0.75, 1.0); }
    return vec4<f32>(0.75, 0.0, 0.0, 1.0);
}";
#[derive(Clone, Copy)]
enum Case {
    Storage,
    FirstColor,
    SecondColor,
    WritableDepth,
    ReadOnlyDepth,
    UnmappedDepth,
    Cached,
}
type RangeChoice = Arc<Mutex<bool>>;
type ObservedResources = Arc<Mutex<Option<GameResources>>>;
type CachedSetup = (Option<GameDraw>, Option<Import>, Option<Import>);

struct ImportGame {
    case: Case,
    wrong_range: RangeChoice,
    resources: ObservedResources,
}
impl GameFeatureFactory for ImportGame {
    fn name(&self) -> &'static str {
        shared::FEATURE
    }
    fn targets(&self, _frame: &worldrunner_render_post::FrameConfig) -> Vec<TargetDeclaration> {
        vec![shared::target_declaration()]
    }
    fn build(&self, build: &GameBuild<'_>) -> Result<Box<dyn FrameFeature>, FrameError> {
        let resident =
            shared::resident_texture(build, "import refusal resident", [191, 0, 0, 255])?;
        *self.resources.lock().unwrap() = Some(build.resources.clone());
        let (producer, right_import, wrong_import) = cached_setup(build, self.case, resident)?;
        let depth = matches!(
            self.case,
            Case::WritableDepth | Case::ReadOnlyDepth | Case::UnmappedDepth
        );
        let storage = matches!(self.case, Case::Storage);
        let (binding, source) = if storage {
            (storage_binding(), STORAGE_WGSL)
        } else if depth {
            (
                super::common::texture_binding(0, shared::SEMANTIC, wgpu::TextureSampleType::Depth),
                DEPTH_WGSL,
            )
        } else {
            (shared::float_binding(), shared::WGSL)
        };
        let mut draw = shared::fullscreen_draw(build, binding, source, vec![])?;
        let mapped_resource = match self.case {
            Case::Cached => Some(shared::target_cell(0, 0)),
            Case::ReadOnlyDepth => Some(ResourceRef::new("scene depth")),
            _ => None,
        };
        if let Some(resource) = mapped_resource {
            draw = draw.reading(vec![(EngineSemantic::named(shared::SEMANTIC), resource)])?;
        }
        let mut frame = ImportFrame {
            case: self.case,
            draw,
            producer,
            resources: build.resources.clone(),
            targets: build.targets.clone(),
            resident,
            wrong_range: self.wrong_range.clone(),
            right_import,
            wrong_import,
        };
        Ok(build
            .fixed_game_pass_source(pass_specs(self.case), move |context| frame.prepare(context)))
    }
}
fn cached_setup(
    build: &GameBuild<'_>,
    case: Case,
    resident: GameTexture,
) -> Result<CachedSetup, FrameError> {
    if !matches!(case, Case::Cached) {
        return Ok((None, None, None));
    }
    let producer = shared::fullscreen_draw(
        build,
        shared::float_binding(),
        shared::WGSL,
        vec![shared::resident_import(&build.resources, resident)?],
    )?;
    let right = shared::target_import(&build.targets, 0..1, 0..1, false)?;
    let wrong = shared::target_import(&build.targets, 0..2, 0..1, false)?;
    Ok((Some(producer), Some(right), Some(wrong)))
}

struct ImportFrame {
    case: Case,
    draw: GameDraw,
    producer: Option<GameDraw>,
    resources: GameResources,
    targets: GameTargets,
    resident: GameTexture,
    wrong_range: RangeChoice,
    right_import: Option<Import>,
    wrong_import: Option<Import>,
}
impl ImportFrame {
    fn prepare(
        &mut self,
        context: &mut PrepareContext<'_>,
    ) -> Result<Vec<worldrunner_render_scene::compositor::ReadyDraw>, FrameError> {
        let mut ready = Vec::new();
        if let Some(producer) = &mut self.producer {
            let imported = shared::resident_import(&self.resources, self.resident)?;
            ready.push(shared::prepare_at(
                context,
                producer,
                entry(0),
                &[imported],
            )?);
        }
        let occurrence = u32::from(matches!(self.case, Case::Cached));
        let imports = self.imports(context, entry(occurrence))?;
        ready.push(shared::prepare_at(
            context,
            &mut self.draw,
            entry(occurrence),
            &imports,
        )?);
        Ok(ready)
    }
    fn imports(
        &self,
        context: &PrepareContext<'_>,
        entry: PassEntry,
    ) -> Result<Vec<Import>, FrameError> {
        match self.case {
            Case::Storage => Ok(vec![shared::resident_import(
                &self.resources,
                self.resident,
            )?]),
            Case::FirstColor | Case::SecondColor => Ok(vec![shared::target_import(
                &self.targets,
                0..1,
                0..1,
                false,
            )?]),
            Case::WritableDepth => Ok(vec![depth_import(context, entry)?]),
            Case::ReadOnlyDepth | Case::UnmappedDepth => Ok(vec![read_depth(context, entry)?]),
            Case::Cached => Ok(vec![
                if *self.wrong_range.lock().unwrap() {
                    self.wrong_import.as_ref()
                } else {
                    self.right_import.as_ref()
                }
                .unwrap()
                .clone(),
            ]),
        }
    }
}
fn storage_binding() -> ResourceBinding {
    ResourceBinding {
        at: BindingAddress { set: 0, binding: 0 },
        source: BindingSource::Engine(EngineSemantic::named(shared::SEMANTIC)),
        visibility: wgpu::ShaderStages::FRAGMENT,
        kind: ResourceKind::StorageImage {
            access: wgpu::StorageTextureAccess::WriteOnly,
            format: wgpu::TextureFormat::Rgba8Unorm,
            dimension: wgpu::TextureViewDimension::D2,
        },
    }
}
fn pass_specs(case: Case) -> Vec<GamePassSpec> {
    match case {
        Case::FirstColor => vec![
            GamePassSpec::new(worldrunner_render_post::GamePassId {
                feature: worldrunner_render_post::GameFeatureId::new("draw-import-refusals"),
                pass: "draw",
                index: 0,
            })
            .at(worldrunner_render_post::FrameState::Final)
            .writing([ColorOutput::Target(shared::target_cell(0, 0))]),
        ],
        Case::SecondColor => vec![
            GamePassSpec::new(worldrunner_render_post::GamePassId {
                feature: worldrunner_render_post::GameFeatureId::new("draw-import-refusals"),
                pass: "draw",
                index: 0,
            })
            .at(worldrunner_render_post::FrameState::Final)
            .writing([
                ColorOutput::Target(shared::target_cell(1, 0)),
                ColorOutput::Target(shared::target_cell(0, 0)),
            ]),
        ],
        Case::WritableDepth => vec![
            GamePassSpec::new(worldrunner_render_post::GamePassId {
                feature: worldrunner_render_post::GameFeatureId::new("draw-import-refusals"),
                pass: "draw",
                index: 0,
            })
            .at(worldrunner_render_post::FrameState::Final)
            .writing([ColorOutput::Frame])
            .with_depth(DepthAccess::ReadWrite),
        ],
        Case::ReadOnlyDepth | Case::UnmappedDepth => vec![
            GamePassSpec::new(worldrunner_render_post::GamePassId {
                feature: worldrunner_render_post::GameFeatureId::new("draw-import-refusals"),
                pass: "draw",
                index: 0,
            })
            .at(worldrunner_render_post::FrameState::Final)
            .writing([ColorOutput::Frame])
            .with_depth(DepthAccess::ReadOnlySampled),
        ],
        Case::Cached => vec![
            GamePassSpec::new(worldrunner_render_post::GamePassId {
                feature: worldrunner_render_post::GameFeatureId::new("draw-import-refusals"),
                pass: "draw",
                index: 0,
            })
            .at(worldrunner_render_post::FrameState::Final)
            .writing([ColorOutput::Target(shared::target_cell(0, 0))]),
            GamePassSpec::new(worldrunner_render_post::GamePassId {
                feature: worldrunner_render_post::GameFeatureId::new("draw-import-refusals"),
                pass: "draw",
                index: 1,
            })
            .at(worldrunner_render_post::FrameState::Final)
            .writing([ColorOutput::Frame])
            .reading_mips([shared::target_cell(0, 0)]),
        ],
        Case::Storage => {
            vec![
                GamePassSpec::new(worldrunner_render_post::GamePassId {
                    feature: worldrunner_render_post::GameFeatureId::new("draw-import-refusals"),
                    pass: "draw",
                    index: 0,
                })
                .at(worldrunner_render_post::FrameState::Final)
                .writing([ColorOutput::Frame]),
            ]
        }
    }
}
fn entry(occurrence: u32) -> PassEntry {
    PassEntry::new(PassSlot::Game(worldrunner_render_post::GamePassId {
        feature: worldrunner_render_post::GameFeatureId::new("draw-import-refusals"),
        pass: "draw",
        index: occurrence,
    }))
}
fn depth_import(context: &PrepareContext<'_>, entry: PassEntry) -> Result<Import, FrameError> {
    let attachment =
        context
            .pass(entry)?
            .depth
            .as_ref()
            .ok_or_else(|| FrameError::FeaturePreparation {
                feature: shared::FEATURE,
                reason: "missing live depth attachment".into(),
            })?;
    let view = context.resource(attachment.resource)?;
    Ok(Import::texture(
        EngineSemantic::named(shared::SEMANTIC),
        view.texture().clone(),
        view.sampled_view(),
    ))
}
fn read_depth(context: &PrepareContext<'_>, entry: PassEntry) -> Result<Import, FrameError> {
    let view = worldrunner_render_scene::compositor::PassTarget::sampled_depth(context, entry)?;
    Ok(Import::texture(
        EngineSemantic::named(shared::SEMANTIC),
        view.texture().clone(),
        view.sampled_view(),
    ))
}
fn bind_groups_built(resources: &ObservedResources) -> u64 {
    resources
        .lock()
        .unwrap()
        .as_ref()
        .unwrap()
        .runtime()
        .stats()
        .bind_groups_built
}

fn rig(case: Case) -> (Rig, RangeChoice, ObservedResources) {
    let wrong = Arc::new(Mutex::new(false));
    let observed = Arc::new(Mutex::new(None));
    let game = Arc::new(ImportGame {
        case,
        wrong_range: wrong.clone(),
        resources: observed.clone(),
    });
    let scene = fixture::quad_scene();
    let rig = Rig::hdr(&scene, fixture::SIZE, |settings| {
        settings.game_passes = worldrunner_render_scene::compositor::GamePasses::new().with(game);
    });
    (rig, wrong, observed)
}
#[test]
fn storage_texture_import_is_refused() {
    let _session = worldrunner_render_scene::test_support::SceneTestSession::acquire();
    let (mut rig, _, _) = rig(Case::Storage);
    shared::assert_refusal(
        rig.render(),
        &format!(
            "pass {}: external binding {} imports a storage texture",
            entry(0),
            shared::SEMANTIC
        ),
    );
}
#[test]
fn primary_color_attachment_import_is_refused() {
    let _session = worldrunner_render_scene::test_support::SceneTestSession::acquire();
    let (mut rig, _, _) = rig(Case::FirstColor);
    shared::assert_refusal(
        rig.render(),
        &format!(
            "pass {}: external texture binding {} aliases a writable attachment",
            entry(0),
            shared::SEMANTIC
        ),
    );
}
#[test]
fn additional_color_attachment_import_is_refused() {
    let _session = worldrunner_render_scene::test_support::SceneTestSession::acquire();
    let (mut rig, _, _) = rig(Case::SecondColor);
    shared::assert_refusal(
        rig.render(),
        &format!(
            "pass {}: external texture binding {} aliases a writable attachment",
            entry(0),
            shared::SEMANTIC
        ),
    );
}
#[test]
fn writable_depth_attachment_import_is_refused() {
    let _session = worldrunner_render_scene::test_support::SceneTestSession::acquire();
    let (mut rig, _, _) = rig(Case::WritableDepth);
    shared::assert_refusal(
        rig.render(),
        &format!(
            "pass {}: external texture binding {} aliases a writable attachment",
            entry(0),
            shared::SEMANTIC
        ),
    );
}
#[test]
fn unmapped_read_only_depth_import_is_refused() {
    let _session = worldrunner_render_scene::test_support::SceneTestSession::acquire();
    let (mut rig, _, _) = rig(Case::UnmappedDepth);
    shared::assert_refusal(
        rig.render(),
        &format!(
            "pass {}: external texture binding {} belongs to this frame or target store and must be mapped",
            entry(0),
            shared::SEMANTIC
        ),
    );
}

#[test]
fn mapped_read_only_depth_import_is_admitted() {
    let _session = worldrunner_render_scene::test_support::SceneTestSession::acquire();
    let (mut rig, _, _) = rig(Case::ReadOnlyDepth);
    let pixels = rig
        .render()
        .expect("mapped read-only depth import should render");
    // The stock quad depth is (5.0 - 0.1) / (10.0 - 0.1) = 0.49495.
    assert_eq!(shared::center(&pixels), [0, REINHARD_075_SRGB, 0, 255]);
    assert_eq!(
        pixels[(24 * fixture::SIZE[0] + 4) as usize],
        [0, 0, REINHARD_075_SRGB, 255]
    );
}
#[test]
fn cached_group_rejects_wrong_range_between_valid_draws() {
    let _session = worldrunner_render_scene::test_support::SceneTestSession::acquire();
    let (mut rig, wrong, observed) = rig(Case::Cached);
    let first = rig.render().unwrap();
    let first_count = bind_groups_built(&observed);
    *wrong.lock().unwrap() = true;
    shared::assert_refusal(
        rig.render(),
        &format!(
            "pass {}: external texture binding {} does not match its declared sampled read",
            entry(1),
            shared::SEMANTIC
        ),
    );
    let second_count = bind_groups_built(&observed);
    *wrong.lock().unwrap() = false;
    let third = rig.render().unwrap();
    let third_count = bind_groups_built(&observed);
    assert!(first_count > 0);
    assert_eq!(shared::center(&first), [REINHARD_075_SRGB, 0, 0, 255]);
    assert_eq!(third, first);
    assert_eq!(second_count, first_count);
    assert_eq!(third_count, first_count);
}
