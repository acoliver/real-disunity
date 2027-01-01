//! Page residency is published only after all page mips are submitted.
use crate::fixture::{Rig, SIZE, quad_scene};
use crate::level_reducer_support::{assert_linear_average, read_level};
use std::sync::{Arc, Mutex};
use worldrunner_render_gpu::{configuration::AllocationBudget, submission::Publications};
use worldrunner_render_post::{
    BuildContext, DrawContext, FeatureDeclaration, FrameError, FrameFeature, PlanningViews,
    PrepareContext, PreparedAccess, PreparedFeature,
};
use worldrunner_render_program::binding::{BindingSource, EngineSemantic};
use worldrunner_render_program::module::{
    StageDeclarations, StageKind, StageModule, StageProgram, StageSource,
};
use worldrunner_render_program::runtime::{ImportedDispatch, ProgramRuntime};
use worldrunner_render_scene::{
    compositor::{
        GameBuild, GameFeatureFactory, GameLevel, GamePasses, GameTargets, LevelAccess,
        LevelReducer, PageArrays, PageArraysDescription, PageArraysError, PagePlan, PageRequest,
        PageWork, PageWrite, ReduceKernel, ReduceRequest, TargetDeclaration, TargetExtent,
    },
    wgpu,
};

const TARGET: &str = "page.reducer.test";
const MIPS: u32 = 5;
const SIZE_PAGE: [u32; 2] = [16, 16];
const FILL_WGSL: &str = r"
@group(0) @binding(0) var image: texture_storage_2d<rgba8unorm, write>;
@compute @workgroup_size(8, 8, 1)
fn fill(@builtin(global_invocation_id) id: vec3<u32>) {
    let size = textureDimensions(image);
    if all(id.xy < size) {
        let x = id.x;
        let y = id.y;
        let r = (x * 17u + y * 3u + PAGE_KEY * 29u + 7u) % 251u;
        let g = (x * 5u + y * 19u + PAGE_KEY * 37u + 31u) % 251u;
        let b = (x * 11u + y * 7u + PAGE_KEY * 43u + 83u) % 251u;
        let a = (x * 13u + y * 23u + PAGE_KEY * 53u + 149u) % 251u;
        textureStore(image, vec2<i32>(id.xy), vec4<f32>(f32(r), f32(g), f32(b), f32(a)) / 255.0);
    }
}";

#[derive(Default)]
struct Observations {
    requested: Vec<u32>,
    omitted_mip: Option<u32>,
    offered: Vec<(u32, u32)>,
    recorded: Vec<(u32, Vec<PageWrite>)>,
    published_during_prepare: Vec<(u32, Option<u32>)>,
    error: Option<PageArraysError>,
}
struct Shared {
    pages: PageArrays<u32>,
    plan: Option<PagePlan<u32>>,
    observations: Observations,
}
type SharedPages = Arc<Mutex<Shared>>;

fn target_declaration() -> TargetDeclaration {
    TargetDeclaration::new(
        TARGET,
        wgpu::TextureFormat::Rgba8Unorm,
        TargetExtent::Fixed(SIZE_PAGE),
    )
    .layers(2)
    .mips(MIPS)
    .persistent()
    .with_usage(
        wgpu::TextureUsages::TEXTURE_BINDING
            | wgpu::TextureUsages::STORAGE_BINDING
            | wgpu::TextureUsages::COPY_SRC,
    )
}

struct PageGame(SharedPages);
impl GameFeatureFactory for PageGame {
    fn name(&self) -> &'static str {
        "page reducer test"
    }

    fn targets(&self, _frame: &worldrunner_render_post::FrameConfig) -> Vec<TargetDeclaration> {
        vec![target_declaration()]
    }

    fn build(&self, context: &GameBuild<'_>) -> Result<Box<dyn FrameFeature>, FrameError> {
        let runtime = ProgramRuntime::new(
            context.context.device().clone(),
            context.context.submission().clone(),
            AllocationBudget(1 << 24),
        );
        let reducer = LevelReducer::build(&runtime).map_err(feature_error)?;
        Ok(Box::new(PageFeature {
            targets: context.targets.clone(),
            shared: self.0.clone(),
            parts: Arc::new(Mutex::new(Parts { runtime, reducer })),
        }))
    }
}

struct Parts {
    runtime: ProgramRuntime,
    reducer: LevelReducer,
}
struct PageFeature {
    targets: GameTargets,
    shared: SharedPages,
    parts: Arc<Mutex<Parts>>,
}
impl FrameFeature for PageFeature {
    fn declare(&self) -> FeatureDeclaration {
        FeatureDeclaration {
            passes: Vec::new(),
            effects: Vec::new(),
        }
    }

    fn plan(
        &self,
        _passes: &mut Vec<worldrunner_render_post::PassDeclaration>,
        views: &mut PlanningViews<'_>,
    ) -> Result<FeatureDeclaration, FrameError> {
        let current =
            Publications::current().ok_or_else(|| feature_error("missing frame publication"))?;
        let mut guard = self.shared.lock().unwrap();
        let shared = &mut *guard;
        let request = PageRequest {
            pages: shared.observations.requested.clone(),
            requirements: Vec::new(),
        };
        let plan = shared
            .pages
            .begin(&current, |_settled| request, &self.targets)
            .map_err(feature_error)?;
        shared.plan = Some(plan.clone());
        for &(key, layer, _) in plan.pages() {
            shared.observations.offered.push((key, layer));
        }
        let writes = plan
            .pages()
            .iter()
            .flat_map(|&(_, layer, _)| {
                (0..MIPS).map(move |mip| target_declaration().mip(layer, mip))
            })
            .collect::<Vec<_>>();
        if !writes.is_empty() {
            self.targets.plan_prepared(&[], &writes, views)?;
        }
        Ok(self.declare())
    }

    fn build(&self, _context: &BuildContext<'_>) -> Result<Box<dyn PreparedFeature>, FrameError> {
        Ok(Box::new(PageFrame {
            targets: self.targets.clone(),
            shared: self.shared.clone(),
            parts: self.parts.clone(),
        }))
    }
}

struct PageFrame {
    targets: GameTargets,
    shared: SharedPages,
    parts: Arc<Mutex<Parts>>,
}
impl PageFrame {
    fn prepare_page(
        &self,
        context: &mut PrepareContext<'_>,
        parts: &mut Parts,
        key: u32,
        layer: u32,
        omitted_mip: Option<u32>,
    ) -> Result<(), FrameError> {
        let mut writes = vec![PageWrite {
            target: TARGET,
            layer,
            mip: 0,
        }];
        self.prepare_fill(context, parts, GameLevel { layer, mip: 0 }, key)?;
        for mip in 1..MIPS {
            let reduced = parts
                .reducer
                .reduce(
                    &mut parts.runtime,
                    context,
                    &self.targets,
                    ReduceRequest {
                        source_target: TARGET,
                        source: GameLevel {
                            layer,
                            mip: mip - 1,
                        },
                        destination_target: TARGET,
                        destination: GameLevel { layer, mip },
                        kernel: ReduceKernel::AverageLinear,
                    },
                )
                .map_err(feature_error)?;
            writes.push(reduced.into());
        }
        writes.retain(|write| Some(write.mip) != omitted_mip);
        self.record(key, writes)
    }

    fn record(&self, key: u32, writes: Vec<PageWrite>) -> Result<(), FrameError> {
        let current =
            Publications::current().ok_or_else(|| feature_error("missing frame publication"))?;
        let mut guard = self.shared.lock().unwrap();
        let shared = &mut *guard;
        let result = shared
            .pages
            .record(current, PageWork::Page(key), &writes, &self.targets);
        let published = shared.pages.published_slot(key);
        let seen = &mut shared.observations;
        seen.published_during_prepare.push((key, published));
        seen.recorded.push((key, writes));
        result.map_err(|error| {
            seen.error = Some(error.clone());
            feature_error(error)
        })
    }

    fn prepare_fill(
        &self,
        context: &mut PrepareContext<'_>,
        parts: &mut Parts,
        level: GameLevel,
        key: u32,
    ) -> Result<(), FrameError> {
        let source = FILL_WGSL.replace("PAGE_KEY", &key.to_string());
        let module = StageProgram::new(
            StageModule {
                source: StageSource::Wgsl(source.into()),
                entry_point: "fill".into(),
                kind: StageKind::Compute,
            },
            StageDeclarations::default(),
        )
        .map_err(feature_error)?
        .with_reflected_resources(|name, kind| match name {
            "image" => Ok((
                BindingSource::Engine(EngineSemantic::named("level.destination")),
                kind,
            )),
            _ => Err(format!("unexpected page fill resource {name}")),
        })
        .map_err(feature_error)?;
        let program = parts
            .runtime
            .compute_program(&module)
            .map_err(feature_error)?;
        let import = self.targets.import_level(
            TARGET,
            EngineSemantic::named("level.destination"),
            level,
            LevelAccess::Storage,
        )?;
        let dispatch = parts
            .runtime
            .prepare_imported_dispatch(&ImportedDispatch {
                program: &program,
                bindings: &[],
                imports: &[import],
                groups: [2, 2, 1],
                owners: &[],
            })
            .map_err(feature_error)?;
        let write = worldrunner_render_post::ResourceRef {
            name: TARGET,
            version: 0,
            mip: 0,
            layer: level.layer,
        };
        context.record_prepared(
            "page level zero",
            PreparedAccess {
                reads: &[],
                writes: &[write],
            },
            Box::new(dispatch),
        )
    }
}

impl PreparedFeature for PageFrame {
    fn prepare(&mut self, context: &mut PrepareContext<'_>) -> Result<(), FrameError> {
        let plan = self
            .shared
            .lock()
            .unwrap()
            .plan
            .clone()
            .ok_or_else(|| feature_error("frame preparation has no page plan"))?;
        let mut parts = self.parts.lock().unwrap();
        for (key, layer, _) in plan.pages() {
            let omitted = self.shared.lock().unwrap().observations.omitted_mip;
            self.prepare_page(context, &mut parts, *key, *layer, omitted)?;
        }
        Ok(())
    }

    fn draw(
        &self,
        _context: &DrawContext,
        _pass: &mut wgpu::RenderPass<'_>,
    ) -> worldrunner_render_post::DrawRecord {
        worldrunner_render_post::DrawRecord::none()
    }
}

fn feature_error(error: impl std::fmt::Display) -> FrameError {
    FrameError::FeaturePreparation {
        feature: "page reducer test",
        reason: error.to_string(),
    }
}

fn rig(shared: &SharedPages) -> Rig {
    let inventory = GamePasses::new().with(Arc::new(PageGame(shared.clone())));
    Rig::new(&quad_scene(), SIZE, |settings| {
        settings.game_passes = inventory;
    })
}
fn setup(keys: &[u32]) -> SharedPages {
    Arc::new(Mutex::new(Shared {
        pages: PageArrays::new(PageArraysDescription {
            page_slots: 2,
            page_targets: vec![TARGET],
            source_layers: 0,
            source_targets: Vec::new(),
            requirement_targets: Vec::new(),
        }),
        plan: None,
        observations: Observations {
            requested: keys.to_vec(),
            ..Observations::default()
        },
    }))
}
fn expected_texel(key: u32, x: u32, y: u32) -> [u8; 4] {
    [
        u8::try_from((x * 17 + y * 3 + key * 29 + 7) % 251).unwrap(),
        u8::try_from((x * 5 + y * 19 + key * 37 + 31) % 251).unwrap(),
        u8::try_from((x * 11 + y * 7 + key * 43 + 83) % 251).unwrap(),
        u8::try_from((x * 13 + y * 23 + key * 53 + 149) % 251).unwrap(),
    ]
}
fn assert_page(rig: &Rig, layer: u32, key: u32) {
    let texture = rig.renderer.game_targets().texture(TARGET).unwrap();
    let zero = read_level(rig, &texture, GameLevel { layer, mip: 0 });
    let expected = (0..16)
        .flat_map(|y| (0..16).map(move |x| expected_texel(key, x, y)))
        .collect::<Vec<_>>();
    assert_eq!(zero, expected);
    let mut previous = zero;
    for mip in 1..MIPS {
        let current = read_level(rig, &texture, GameLevel { layer, mip });
        let extent = 16 >> (mip - 1);
        assert_linear_average(&previous, &current, extent, extent);
        previous = current;
    }
}
fn next_frame(rig: &mut Rig) {
    rig.render().unwrap();
}

#[test]
fn submitted_page_is_published_at_next_begin_with_all_reducer_writes() {
    let _session = worldrunner_render_scene::test_support::SceneTestSession::acquire();
    let shared = setup(&[1]);
    let mut rig = rig(&shared);
    rig.render().unwrap();
    {
        let shared = shared.lock().unwrap();
        let writes = &shared.observations.recorded[0].1;
        assert_eq!(writes.len(), MIPS as usize);
        assert!(
            writes
                .iter()
                .all(|write| write.target == TARGET && write.layer == 0)
        );
        assert_eq!(
            writes.iter().map(|write| write.mip).collect::<Vec<_>>(),
            (0..MIPS).collect::<Vec<_>>()
        );
        assert_eq!(shared.observations.published_during_prepare[0], (1, None));
        assert_eq!(shared.pages.published_slot(1), None);
    }
    next_frame(&mut rig);
    assert_eq!(shared.lock().unwrap().pages.published_slot(1), Some(0));
    assert_page(&rig, 0, 1);
}

#[test]
fn cancelled_page_is_offered_again_in_its_layer_then_published_on_submit() {
    let _session = worldrunner_render_scene::test_support::SceneTestSession::acquire();
    let shared = setup(&[2]);
    let mut rig = rig(&shared);
    rig.render_cancelled().unwrap();
    assert_eq!(shared.lock().unwrap().pages.published_slot(2), None);
    rig.render_cancelled().unwrap();
    assert_eq!(shared.lock().unwrap().pages.published_slot(2), None);
    assert_eq!(
        shared
            .lock()
            .unwrap()
            .observations
            .offered
            .iter()
            .map(|(_, layer)| *layer)
            .collect::<Vec<_>>(),
        vec![0, 0]
    );
    rig.render().unwrap();
    next_frame(&mut rig);
    assert_eq!(shared.lock().unwrap().pages.published_slot(2), Some(0));
    assert_page(&rig, 0, 2);
}

#[test]
fn missing_lower_mip_rejects_record_without_submission_or_publication() {
    let _session = worldrunner_render_scene::test_support::SceneTestSession::acquire();
    let shared = setup(&[3]);
    shared.lock().unwrap().observations.omitted_mip = Some(3);
    let mut rig = rig(&shared);
    let before = rig.context.submission().submitted_serial();
    for _ in 0..2 {
        assert!(rig.render().is_err());
        assert_eq!(rig.context.submission().submitted_serial(), before);
    }
    let shared = shared.lock().unwrap();
    assert_eq!(
        shared.observations.error,
        Some(PageArraysError::InvalidWrites)
    );
    assert_eq!(shared.observations.offered, [(3, 0), (3, 0)]);
    assert_eq!(shared.pages.published_slot(3), None);
}

#[test]
fn recycled_layer_rewrites_every_mip_before_publication() {
    let _session = worldrunner_render_scene::test_support::SceneTestSession::acquire();
    let shared = setup(&[10]);
    let mut rig = rig(&shared);
    rig.render().unwrap();
    next_frame(&mut rig);
    assert_page(&rig, 0, 10);
    shared.lock().unwrap().observations.requested = vec![20];
    rig.render().unwrap();
    next_frame(&mut rig);
    assert_eq!(shared.lock().unwrap().pages.published_slot(20), Some(1));
    assert_page(&rig, 1, 20);
    for mip in 0..MIPS {
        assert!(rig.renderer.game_targets().is_mip_written(TARGET, 0, mip));
    }
    shared.lock().unwrap().observations.requested = vec![30];
    rig.render_cancelled().unwrap();
    assert_eq!(shared.lock().unwrap().pages.published_slot(30), None);
    assert_eq!(
        shared
            .lock()
            .unwrap()
            .observations
            .published_during_prepare
            .last(),
        Some(&(30, None))
    );
    rig.render_cancelled().unwrap();
    assert_eq!(shared.lock().unwrap().pages.published_slot(30), None);
    assert_eq!(
        shared.lock().unwrap().observations.offered.last(),
        Some(&(30, 0))
    );
    rig.render().unwrap();
    assert_eq!(shared.lock().unwrap().pages.published_slot(30), None);
    next_frame(&mut rig);
    assert_eq!(shared.lock().unwrap().pages.published_slot(30), Some(0));
    assert_page(&rig, 0, 30);
}
