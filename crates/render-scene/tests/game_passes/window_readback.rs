//! A game reads a small window of a declared target back every frame through a ring of staging
//! slots declared once: the exact texels of the window, the clamped window at an edge, slots
//! reused over many frames, and the request number each answer carries.
use super::common::{self, graphics};
use super::fixture::{Rig, SIZE, quad_scene};
use std::sync::Arc;
use std::time::Duration;
use worldrunner_render_post::{
    BuildContext, DrawContext, FeatureDeclaration, FrameError, FrameFeature, FrameState,
    GameFeatureId, GamePassId, PassDeclaration, PassEntry, PassSlot, PlanningViews, PrepareContext,
    PreparedFeature, ResourceRef,
};
use worldrunner_render_program::module::StageDeclarations;
use worldrunner_render_program::runtime::{
    GraphicsProgram, ImportedDraw, ImportedGeometry, PreparedProgramDraw,
};
use worldrunner_render_program::state::RasterState;
use worldrunner_render_scene::{
    compositor::{
        ColorOutput, GameBuild, GameFeatureFactory, GameLevel, GamePassSpec, GamePasses,
        GameResourceError, GameResources, GameTargets, GameWindowDeclaration, GameWindowRead,
        GameWindowReadback, GameWindowRequest, PassTarget, TargetDeclaration, TargetExtent,
        WindowReadbackError,
    },
    wgpu,
};

const FEATURE: GameFeatureId = GameFeatureId::new("window-readback");

const fn game_id(pass: &'static str, index: u32) -> GamePassId {
    GamePassId {
        feature: FEATURE,
        pass,
        index,
    }
}

/// An id-like image: red is the column, green the row, blue 7.
const IDS: &str = "window.ids";
/// A float image whose texel is [`float_at`].
const FLOAT: &str = "window.float";
/// Not a multiple of the copy alignment in bytes, so rows are padded in the staging.
const LEVEL: [u32; 2] = [20, 14];

const WGSL: &str = "
@vertex fn vs(@builtin(vertex_index) i: u32) -> @builtin(position) vec4<f32> {
    let corner = vec2<f32>(f32((i << 1u) & 2u), f32(i & 2u));
    return vec4<f32>(corner * 2.0 - 1.0, 0.0, 1.0);
}
@fragment fn ids(@builtin(position) at: vec4<f32>) -> @location(0) vec4<f32> {
    let texel = floor(at.xy);
    return vec4<f32>(texel.x / 255.0, texel.y / 255.0, 7.0 / 255.0, 1.0);
}
@fragment fn floats(@builtin(position) at: vec4<f32>) -> @location(0) vec4<f32> {
    let texel = floor(at.xy);
    return vec4<f32>(texel.x * 0.5 + texel.y * 64.0 + 0.0625, 0.0, 0.0, 1.0);
}";

/// What the float pass writes at a texel, exact in `f32`.
#[expect(clippy::cast_precision_loss, reason = "a handful of texels")]
fn float_at(x: u32, y: u32) -> f32 {
    x as f32 * 0.5 + y as f32 * 64.0 + 0.0625
}

const IDS_ID: GamePassId = game_id("ids", 0);
const FLOAT_ID: GamePassId = game_id("float", 0);
const IDS_ENTRY: PassEntry = PassEntry::new(PassSlot::Game(IDS_ID));
const FLOAT_ENTRY: PassEntry = PassEntry::new(PassSlot::Game(FLOAT_ID));

fn written(name: &'static str) -> ResourceRef {
    ResourceRef {
        name,
        version: 0,
        mip: 0,
        layer: 0,
    }
}

#[derive(Default)]
struct Kept {
    resources: Option<GameResources>,
    targets: Option<GameTargets>,
    ids: Option<GameWindowReadback>,
    floats: Option<GameWindowReadback>,
}

thread_local! {
    static KEPT: std::cell::RefCell<Kept> = std::cell::RefCell::new(Kept::default());
}

/// Empties [`KEPT`] when dropped, also while a failed assertion unwinds, so the renderer's
/// resources it holds drop before the thread's other locals.
struct ClearKept;

impl Drop for ClearKept {
    fn drop(&mut self) {
        KEPT.with_borrow_mut(|kept| *kept = Kept::default());
    }
}

struct Pass {
    targets: GameTargets,
    resources: GameResources,
    ids: GraphicsProgram,
    floats: GraphicsProgram,
    draws: parking_lot::RwLock<Vec<(PassEntry, PreparedProgramDraw)>>,
}

#[derive(Clone)]
struct PassFeature(Arc<Pass>);

impl FrameFeature for PassFeature {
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
        for (id, target) in [(IDS_ID, IDS), (FLOAT_ID, FLOAT)] {
            let spec = GamePassSpec::new(id)
                .at(FrameState::UnderOpaque)
                .writing([ColorOutput::Target(written(target))]);
            declared.push(self.0.targets.plan_pass(&spec, passes, views)?);
        }
        Ok(FeatureDeclaration {
            passes: declared,
            effects: Vec::new(),
        })
    }

    fn build(&self, _context: &BuildContext<'_>) -> Result<Box<dyn PreparedFeature>, FrameError> {
        Ok(Box::new(self.clone()))
    }
}

impl PreparedFeature for PassFeature {
    fn prepare(&mut self, context: &mut PrepareContext<'_>) -> Result<(), FrameError> {
        let pass = &self.0;
        if !pass.draws.read().is_empty() {
            return Ok(());
        }
        for (entry, program) in [(IDS_ENTRY, &pass.ids), (FLOAT_ENTRY, &pass.floats)] {
            let target = PassTarget::of(context, entry)?;
            let signature = target
                .signature()
                .map_err(|error| common::program_error("window", &error))?;
            let state = target.render_state(RasterState {
                cull: None,
                front_face: wgpu::FrontFace::Ccw,
                alpha_to_coverage: false,
            });
            let draw = pass
                .resources
                .runtime()
                .prepare_imported_draw(
                    &ImportedDraw {
                        program,
                        state: &state,
                        vertex_inputs: &[],
                        bindings: &[],
                        imports: &[],
                        sets: &[],
                        topology: wgpu::PrimitiveTopology::TriangleList,
                        geometry: &ImportedGeometry::Vertices { first: 0, count: 3 },
                        instances: 0..1,
                        owners: &[],
                    },
                    signature,
                )
                .map_err(|error| common::program_error("window", &error))?;
            target.admit("window", &draw)?;
            pass.draws.write().push((entry, draw));
        }
        Ok(())
    }

    fn draw(
        &self,
        context: &DrawContext,
        pass: &mut wgpu::RenderPass<'_>,
    ) -> worldrunner_render_post::DrawRecord {
        for (entry, draw) in self.0.draws.read().iter() {
            if *entry == context.entry {
                worldrunner_render_program::record::ProgramPass::new(pass)
                    .record(draw, &worldrunner_render_program::record::DrawOffsets::NONE);
            }
        }
        worldrunner_render_post::DrawRecord::none()
    }
}

struct WindowGame {
    slots: u32,
}

impl GameFeatureFactory for WindowGame {
    fn name(&self) -> &'static str {
        "window readback"
    }

    fn targets(&self, _frame: &worldrunner_render_post::FrameConfig) -> Vec<TargetDeclaration> {
        let copy = wgpu::TextureUsages::COPY_SRC;
        vec![
            TargetDeclaration::new(
                IDS,
                wgpu::TextureFormat::Rgba8Unorm,
                TargetExtent::Fixed(LEVEL),
            )
            .with_usage(copy),
            TargetDeclaration::new(
                FLOAT,
                wgpu::TextureFormat::R32Float,
                TargetExtent::Fixed(LEVEL),
            )
            .with_usage(copy),
        ]
    }

    fn build(&self, context: &GameBuild<'_>) -> Result<Box<dyn FrameFeature>, FrameError> {
        let resources = context.resources.clone();
        let ring = |target, extent| {
            resources.declare_window_readback(
                &context.targets,
                &GameWindowDeclaration {
                    target,
                    max_extent: extent,
                    slots: self.slots,
                },
            )
        };
        let ids = ring(IDS, [9, 9])?;
        let floats = ring(FLOAT, [3, 3])?;
        let program = |entry: &str| {
            let stage = StageDeclarations::default;
            graphics(&resources.runtime(), WGSL, "vs", entry, stage(), stage())
        };
        let (id_program, float_program) = (program("ids"), program("floats"));
        KEPT.with_borrow_mut(|kept| {
            kept.resources = Some(resources.clone());
            kept.targets = Some(context.targets.clone());
            kept.ids = Some(ids);
            kept.floats = Some(floats);
        });
        Ok(Box::new(PassFeature(Arc::new(Pass {
            targets: context.targets.clone(),
            resources,
            ids: id_program,
            floats: float_program,
            draws: parking_lot::RwLock::new(Vec::new()),
        }))))
    }
}

fn rig(slots: u32) -> Rig {
    Rig::new(&quad_scene(), SIZE, |settings| {
        settings.game_passes = GamePasses::new().with(Arc::new(WindowGame { slots }));
    })
}

fn kept<T>(
    use_kept: impl FnOnce(&GameResources, &GameTargets, GameWindowReadback, GameWindowReadback) -> T,
) -> T {
    KEPT.with_borrow(|kept| {
        use_kept(
            kept.resources.as_ref().unwrap(),
            kept.targets.as_ref().unwrap(),
            kept.ids.unwrap(),
            kept.floats.unwrap(),
        )
    })
}

fn ask_ids(frame: u64, centre: [i32; 2]) -> Result<(), GameResourceError> {
    kept(|resources, targets, ids, _| {
        let request = GameWindowRequest::centered(frame, GameLevel::default(), centre, [9, 9]);
        resources.request_window(ids, targets, &request)
    })
}

fn take_ids() -> Result<Option<GameWindowRead>, GameResourceError> {
    kept(|resources, _, ids, _| resources.take_window_read_back(ids))
}

fn take_floats() -> Result<Option<GameWindowRead>, GameResourceError> {
    kept(|resources, _, _, floats| resources.take_window_read_back(floats))
}

fn poll(rig: &Rig) {
    rig.context.submission().wait_submitted().unwrap();
    rig.context
        .device()
        .poll(wgpu::PollType::Wait {
            submission_index: None,
            timeout: Some(Duration::from_secs(30)),
        })
        .unwrap();
}

/// What the id pass writes at the window's texels, rows tightly packed.
fn expected_ids(origin: [u32; 2], extent: [u32; 2]) -> Vec<u8> {
    let channel = |value: u32| u8::try_from(value).unwrap();
    (origin[1]..origin[1] + extent[1])
        .flat_map(|y| {
            (origin[0]..origin[0] + extent[0]).flat_map(move |x| [channel(x), channel(y), 7, 255])
        })
        .collect()
}

/// The answer after the host polls the device: not before, and once.
fn delivered(
    rig: &Rig,
    take: fn() -> Result<Option<GameWindowRead>, GameResourceError>,
) -> GameWindowRead {
    assert_eq!(take().unwrap(), None, "delivered only once the host polls");
    poll(rig);
    take()
        .unwrap()
        .expect("the window is delivered after the frame")
}

#[test]
fn a_window_around_the_cursor_reads_back_exactly() {
    let _session = worldrunner_render_scene::test_support::SceneTestSession::acquire();
    let _clear = ClearKept;
    let mut rig = rig(2);
    ask_ids(41, [8, 6]).unwrap();
    rig.render().unwrap();
    let read = delivered(&rig, take_ids);
    assert_eq!(read.frame, 41);
    assert_eq!(read.origin, [4, 2]);
    assert_eq!(read.extent, [9, 9]);
    assert_eq!(read.format, wgpu::TextureFormat::Rgba8Unorm);
    assert_eq!(read.bytes, expected_ids([4, 2], [9, 9]));
    assert_eq!(read.texel(4, 4), [8, 6, 7, 255], "the centre texel");
    assert_eq!(take_ids().unwrap(), None, "delivered once");
}

#[test]
fn a_window_over_an_edge_returns_the_clamped_window() {
    let _session = worldrunner_render_scene::test_support::SceneTestSession::acquire();
    let _clear = ClearKept;
    let mut rig = rig(2);
    for (frame, (centre, origin)) in [
        ([0, 0], [0, 0]),
        ([19, 13], [11, 5]),
        ([-50, 90], [0, 5]),
        ([2, 13], [0, 5]),
    ]
    .into_iter()
    .enumerate()
    {
        let frame = frame as u64;
        ask_ids(frame, centre).unwrap();
        rig.render().unwrap();
        let read = delivered(&rig, take_ids);
        assert_eq!((read.frame, read.origin), (frame, origin), "{centre:?}");
        assert_eq!(read.bytes, expected_ids(origin, [9, 9]), "{centre:?}");
    }
}

#[test]
fn a_float_window_reads_back_with_rows_unpadded() {
    let _session = worldrunner_render_scene::test_support::SceneTestSession::acquire();
    let _clear = ClearKept;
    let mut rig = rig(1);
    kept(|resources, targets, _, floats| {
        let request = GameWindowRequest {
            frame: 5,
            level: GameLevel::default(),
            origin: [17, 12],
            extent: [3, 2],
        };
        resources.request_window(floats, targets, &request).unwrap();
    });
    rig.render().unwrap();
    let read = delivered(&rig, take_floats);
    assert_eq!(
        (read.frame, read.origin, read.extent),
        (5, [17, 12], [3, 2])
    );
    assert_eq!(read.format, wgpu::TextureFormat::R32Float);
    let expected: Vec<u8> = (12..14)
        .flat_map(|y| (17..20).map(move |x| float_at(x, y)))
        .flat_map(f32::to_le_bytes)
        .collect();
    assert_eq!(read.bytes, expected);
}

#[test]
fn slots_are_reused_every_frame_and_each_answer_names_its_request() {
    let _session = worldrunner_render_scene::test_support::SceneTestSession::acquire();
    let _clear = ClearKept;
    let mut rig = rig(2);
    let held = kept(|resources, _, _, _| resources.runtime().live_bytes());
    for frame in 0..7_i32 {
        let centre = [frame * 3, frame * 2];
        ask_ids(1000 + u64::try_from(frame).unwrap(), centre).unwrap();
        rig.render().unwrap();
        let read = delivered(&rig, take_ids);
        let origin = [
            u32::try_from((frame * 3 - 4).clamp(0, 11)).unwrap(),
            u32::try_from((frame * 2 - 4).clamp(0, 5)).unwrap(),
        ];
        assert_eq!(read.frame, 1000 + u64::try_from(frame).unwrap());
        assert_eq!(read.origin, origin);
        assert_eq!(read.bytes, expected_ids(origin, [9, 9]));
    }
    assert_eq!(
        kept(|resources, _, _, _| resources.runtime().live_bytes()),
        held,
        "no frame admitted anything"
    );
}

#[test]
fn windows_in_flight_are_delivered_in_order_and_a_full_ring_is_refused() {
    let _session = worldrunner_render_scene::test_support::SceneTestSession::acquire();
    let _clear = ClearKept;
    let mut rig = rig(2);
    ask_ids(1, [5, 5]).unwrap();
    rig.render().unwrap();
    ask_ids(2, [15, 9]).unwrap();
    rig.render().unwrap();
    assert!(matches!(
        ask_ids(3, [9, 9]),
        Err(GameResourceError::Window {
            error: WindowReadbackError::RingFull { slots: 2 },
            ..
        })
    ));
    assert_eq!(take_ids().unwrap(), None);
    poll(&rig);
    let first = take_ids().unwrap().unwrap();
    let second = take_ids().unwrap().unwrap();
    assert_eq!((first.frame, first.origin), (1, [1, 1]));
    assert_eq!((second.frame, second.origin), (2, [11, 5]));
    assert_eq!(first.bytes, expected_ids([1, 1], [9, 9]));
    assert_eq!(second.bytes, expected_ids([11, 5], [9, 9]));
    ask_ids(3, [9, 9]).expect("both slots are free again");
}

#[test]
fn a_cancelled_frame_asks_again_for_the_next_frame() {
    let _session = worldrunner_render_scene::test_support::SceneTestSession::acquire();
    let _clear = ClearKept;
    let mut rig = rig(1);
    ask_ids(9, [10, 7]).unwrap();
    rig.render_cancelled().unwrap();
    poll(&rig);
    assert_eq!(
        take_ids().unwrap(),
        None,
        "a cancelled frame delivers nothing"
    );
    rig.render().unwrap();
    let read = delivered(&rig, take_ids);
    assert_eq!((read.frame, read.origin), (9, [6, 3]));
    assert_eq!(read.bytes, expected_ids([6, 3], [9, 9]));
}
