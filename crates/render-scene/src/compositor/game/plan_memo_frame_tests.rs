//! A memoized plan places a pass exactly as the planning walk does, across frames whose
//! producers change: the declaration, the feature pass and the views it adds to the frame's
//! binding table. A game fills a persistent target in the frames before a submitted frame has
//! written it, and samples it in every frame, as a terrain feature fills its index texture
//! once and draws with it every frame. The frames are encoded on wgpu's no-op device, so each one
//! is also scheduled by the post chain that runs the game's frames.
use super::{
    ColorOutput, DepthAccess, GamePassSpec, GameTargets, TargetDeclaration, TargetExtent,
    TargetStore, reconcile_loads,
};
use crate::compositor::forward_order::forward_order;
use std::sync::Arc;
use worldrunner_render_gpu::submission::SubmissionAuthority;
use worldrunner_render_post::{
    AttachmentDeclaration, AttachmentLoad, AttachmentView, BorrowedFeature, CopyOutput,
    DrawContext, FeatureDeclaration, FeaturePass, FrameConfig, FrameEntries, FrameError, FramePlan,
    FrameState, GameFeatureId, GamePassId, PassDeclaration, PassSlot, PlanningViews, PostChain,
    PrepareContext, PreparedFeature, ResourceRef, Resources, SceneDepth,
};

const COLOR: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8Unorm;
const DEPTH: wgpu::TextureFormat = wgpu::TextureFormat::Depth32Float;
const SIZE: [u32; 2] = [8, 8];
const FEATURE: GameFeatureId = GameFeatureId::new("memo frame");
const fn game_id(pass: &'static str, index: u32) -> GamePassId {
    GamePassId {
        feature: FEATURE,
        pass,
        index,
    }
}
const INDEX: ResourceRef = ResourceRef::new("memo index");
const SCENE_COLOR: ResourceRef = ResourceRef::new("scene color");
const SCENE_DEPTH: ResourceRef = ResourceRef::new("scene depth");

/// One device for the game's targets, the frame's own attachments and the chain that encodes it.
struct Rig {
    device: wgpu::Device,
    queue: wgpu::Queue,
    targets: GameTargets,
    stock: Vec<AttachmentView>,
}

impl Rig {
    fn new() -> Self {
        let (device, queue) = wgpu::Device::noop(&wgpu::DeviceDescriptor::default());
        let store = TargetStore::build(
            &device,
            None,
            &[TargetDeclaration::new(INDEX.name, COLOR, TargetExtent::Fixed(SIZE)).persistent()],
            SIZE,
        );
        let texture = |label, format| {
            device.create_texture(&wgpu::TextureDescriptor {
                label: Some(label),
                size: wgpu::Extent3d {
                    width: SIZE[0],
                    height: SIZE[1],
                    depth_or_array_layers: 1,
                },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format,
                usage: wgpu::TextureUsages::RENDER_ATTACHMENT
                    | wgpu::TextureUsages::TEXTURE_BINDING,
                view_formats: &[],
            })
        };
        let stock = vec![
            AttachmentView::new(SCENE_COLOR, &texture("scene color", COLOR)).unwrap(),
            AttachmentView::new(SCENE_DEPTH, &texture("scene depth", DEPTH)).unwrap(),
        ];
        Self {
            targets: GameTargets::new(Arc::new(store)),
            device,
            queue,
            stock,
        }
    }

    /// A submitted frame left contents in the index, as the engine records it.
    fn submit_index_write(&self) {
        let backing = self.targets.store().backing(INDEX.name).unwrap();
        backing.record(&[super::targets::SubresourceWrite {
            layer: 0,
            mip: 0,
            stored: true,
        }]);
    }
}

fn attachment(resource: ResourceRef, format: wgpu::TextureFormat) -> AttachmentDeclaration {
    AttachmentDeclaration {
        resource,
        format,
        size: SIZE,
        samples: 1,
        load: if format == DEPTH {
            AttachmentLoad::ClearDepth(1.0)
        } else {
            AttachmentLoad::ClearColor(wgpu::Color::BLACK)
        },
        store: wgpu::StoreOp::Store,
        read_only: false,
    }
}

fn opaque() -> PassDeclaration {
    let mut pass = PassDeclaration::new(PassSlot::Opaque);
    pass.color = Some(attachment(SCENE_COLOR, COLOR));
    pass.depth = Some(attachment(SCENE_DEPTH, DEPTH));
    pass
}

/// A frame whose clear moved from Opaque to `DeferredLighting` for the lit route.
fn lit_frame(rig: &Rig, specs: &[GamePassSpec], clear: wgpu::Color) -> Planned {
    let mut passes = vec![opaque()];
    passes[0].color.as_mut().unwrap().load = AttachmentLoad::Load;
    let mut lighting = PassDeclaration::new(PassSlot::DeferredLighting);
    let mut color = attachment(SCENE_COLOR, COLOR);
    color.load = AttachmentLoad::ClearColor(clear);
    lighting.color = Some(color);
    passes.push(lighting);
    let mut views = rig.stock.clone();
    let mut table = PlanningViews::new(&mut views);
    let features: Vec<_> = specs
        .iter()
        .map(|spec| {
            rig.targets
                .plan_pass(spec, &mut passes, &mut table)
                .unwrap()
        })
        .collect();
    let feature = FeatureDeclaration {
        passes: features.clone(),
        effects: Vec::new(),
    };
    forward_order(&mut passes, &[&feature], &views, None).unwrap();
    reconcile_loads(&mut passes);
    Planned {
        passes,
        views,
        features,
    }
}
/// One declaration exactly as the binding table holds it: its resource, the declared contents
/// (kept, initialized allocation), and the texture it selects, comparable across plans.
fn row(view: &AttachmentView) -> (ResourceRef, bool, bool, wgpu::Texture) {
    (
        view.resource(),
        view.retained(),
        view.allocation_initialized(),
        view.texture().clone(),
    )
}

pub(super) fn rows(views: &[AttachmentView]) -> Vec<(ResourceRef, bool, bool, wgpu::Texture)> {
    views.iter().map(row).collect()
}

/// The producer: fills the index, planned only while no submitted frame has written it.
fn fill() -> GamePassSpec {
    GamePassSpec::new(game_id("index fill", 0))
        .at(FrameState::UnderOpaque)
        .writing([ColorOutput::Target(INDEX)])
}

/// The reader: draws the frame's colour with the index sampled, every frame.
fn draw() -> GamePassSpec {
    GamePassSpec::new(game_id("index draw", 0))
        .at(FrameState::UnderOpaque)
        .writing([ColorOutput::Frame])
        .with_depth(DepthAccess::ReadWrite)
        .reading([INDEX])
}

/// One frame's plan: the ordered pass list, the binding table and the game's feature passes.
struct Planned {
    passes: Vec<PassDeclaration>,
    views: Vec<AttachmentView>,
    features: Vec<FeaturePass>,
}

impl Planned {
    /// What the binding table holds, comparable across plans: each view's resource, whether
    /// it declares kept contents or an initialized allocation, and its texture.
    fn table(&self) -> Vec<(ResourceRef, bool, bool, wgpu::Texture)> {
        rows(&self.views)
    }
}

/// Plans `specs` after the frame's Opaque through `place`, then orders the list and reconciles
/// its loads as the stock plan does.
fn plan_frame(
    rig: &Rig,
    specs: &[GamePassSpec],
    place: impl Fn(
        &GameTargets,
        &GamePassSpec,
        &mut Vec<PassDeclaration>,
        &mut PlanningViews<'_>,
    ) -> Result<FeaturePass, FrameError>,
) -> Planned {
    let mut passes = vec![opaque()];
    let mut views = rig.stock.clone();
    let mut table = PlanningViews::new(&mut views);
    let features: Vec<_> = specs
        .iter()
        .map(|spec| place(&rig.targets, spec, &mut passes, &mut table).unwrap())
        .collect();
    let feature = FeatureDeclaration {
        passes: features.clone(),
        effects: Vec::new(),
    };
    forward_order(&mut passes, &[&feature], &views, None).unwrap();
    reconcile_loads(&mut passes);
    Planned {
        passes,
        views,
        features,
    }
}

fn memoized(rig: &Rig, specs: &[GamePassSpec]) -> Planned {
    plan_frame(rig, specs, |targets, spec, passes, views| {
        targets.plan_pass(spec, passes, views)
    })
}

/// The same frame planned by the walk alone, which neither reads nor fills the memo.
fn fresh(rig: &Rig, specs: &[GamePassSpec]) -> Planned {
    plan_frame(rig, specs, |targets, spec, passes, views| {
        targets
            .plan_pass_uncached(
                spec,
                &*super::plan_memo::source_for_plan(targets, spec, passes)?,
            )?
            .place(passes, views)
    })
}

struct Nothing;

impl PreparedFeature for Nothing {
    fn prepare(&mut self, _context: &mut PrepareContext<'_>) -> Result<(), FrameError> {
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

/// Encodes the planned frame with the post chain, which schedules it against its binding table:
/// every read needs an earlier writer in the list or a view with kept contents.
fn schedule(rig: &Rig, planned: &Planned) -> Result<(), FrameError> {
    let mut chain = PostChain::new(
        &rig.device,
        &worldrunner_render_gpu::census::MemoryCensus::new(),
        FrameConfig::new(SIZE, COLOR, 1),
        Resources::default(),
        CopyOutput::new(&rig.device, COLOR),
        SceneDepth::Independent,
    )
    .unwrap();
    let mut game = Nothing;
    let mut borrowed = [BorrowedFeature {
        declaration: FeatureDeclaration {
            passes: planned.features.clone(),
            effects: Vec::new(),
        },
        prepared: &mut game,
    }];
    let mut encoder = SubmissionAuthority::new(rig.queue.clone())
        .begin(&rig.device)
        .unwrap();
    chain.encode_geometry(
        &rig.device,
        &mut encoder,
        &FramePlan {
            entries: FrameEntries::Declared(&planned.passes),
            views: &planned.views,
            requested: &[],
        },
        &mut borrowed,
    )
}

/// Plans one frame through the memo and through the walk alone, requires them to agree and the
/// memoized frame to schedule, and returns how many plans the memo computed for it.
fn frame(rig: &Rig, specs: &[GamePassSpec], name: &str) -> u64 {
    let before = rig.targets.plan_computations();
    let memo = memoized(rig, specs);
    let computed = rig.targets.plan_computations() - before;
    assert_eq!(schedule(rig, &memo), Ok(()), "{name}: the frame schedules");
    let walk = fresh(rig, specs);
    assert_eq!(memo.passes, walk.passes, "{name}: the pass list");
    assert_eq!(memo.features, walk.features, "{name}: the feature passes");
    assert_eq!(memo.table(), walk.table(), "{name}: the binding table");
    computed
}

#[test]
fn lit_route_frame_writer_starts_with_the_frame_colour_clear() {
    let rig = Rig::new();
    let writer = GamePassSpec::new(game_id("index fill", 0))
        .at(FrameState::UnderOpaque)
        .writing([ColorOutput::Frame]);
    let planned = lit_frame(&rig, &[writer], wgpu::Color::RED);
    assert_eq!(schedule(&rig, &planned), Ok(()));
}
#[test]
fn an_empty_game_frame_writer_preserves_the_stock_clear() {
    let rig = Rig::new();
    let writer = GamePassSpec::new(game_id("index fill", 0))
        .at(FrameState::UnderOpaque)
        .writing([ColorOutput::Frame]);
    let planned = lit_frame(&rig, &[writer], wgpu::Color::RED);
    let first = planned
        .passes
        .iter()
        .find(|pass| pass.slot == PassSlot::Game(game_id("index fill", 0)))
        .unwrap();
    assert_eq!(
        first.color.as_ref().unwrap().load,
        AttachmentLoad::ClearColor(wgpu::Color::RED)
    );
    assert_eq!(schedule(&rig, &planned), Ok(()));
}

#[test]
fn a_second_game_frame_writer_loads_the_first_writer() {
    let rig = Rig::new();
    let writers = [
        GamePassSpec::new(game_id("index fill", 0))
            .at(FrameState::UnderOpaque)
            .writing([ColorOutput::Frame]),
        GamePassSpec::new(game_id("index draw", 0))
            .at(FrameState::UnderOpaque)
            .writing([ColorOutput::Frame]),
    ];
    let planned = lit_frame(&rig, &writers, wgpu::Color::RED);
    let mut game_writers = planned
        .passes
        .iter()
        .filter(|pass| matches!(pass.slot, PassSlot::Game(id) if id.feature == FEATURE));
    assert_eq!(
        game_writers.next().unwrap().color.as_ref().unwrap().load,
        AttachmentLoad::ClearColor(wgpu::Color::RED)
    );
    assert_eq!(
        game_writers.next().unwrap().color.as_ref().unwrap().load,
        AttachmentLoad::Load
    );
    for slot in [PassSlot::DeferredLighting, PassSlot::Opaque] {
        let pass = planned
            .passes
            .iter()
            .find(|pass| pass.slot == slot)
            .unwrap();
        assert_eq!(pass.color.as_ref().unwrap().load, AttachmentLoad::Load);
    }
    assert_eq!(schedule(&rig, &planned), Ok(()));
}

#[test]
fn a_replanned_frame_writer_keeps_the_current_route_clear() {
    let rig = Rig::new();
    let writer = GamePassSpec::new(game_id("index fill", 0))
        .at(FrameState::UnderOpaque)
        .writing([ColorOutput::Frame]);
    for clear in [wgpu::Color::BLACK, wgpu::Color::RED] {
        let planned = lit_frame(&rig, std::slice::from_ref(&writer), clear);
        let first = planned
            .passes
            .iter()
            .find(|pass| pass.slot == PassSlot::Game(game_id("index fill", 0)))
            .unwrap();
        assert_eq!(
            first.color.as_ref().unwrap().load,
            AttachmentLoad::ClearColor(clear)
        );
        assert_eq!(schedule(&rig, &planned), Ok(()));
    }
}

#[test]
fn a_cached_draw_loads_only_when_an_earlier_pass_writes_the_frame() {
    let rig = Rig::new();
    rig.submit_index_write();
    let earlier = GamePassSpec::new(game_id("index fill", 0))
        .at(FrameState::UnderOpaque)
        .writing([ColorOutput::Frame])
        .with_depth(DepthAccess::ReadWrite);
    // Only the preceding writer changes. Reconciliation must not modify the cached declaration.
    for (has_writer, expected) in [(false, 1), (true, 1), (false, 0), (true, 0)] {
        let specs = if has_writer {
            vec![earlier.clone(), draw()]
        } else {
            vec![draw()]
        };
        let before = rig.targets.plan_computations();
        let planned = memoized(&rig, &specs);
        assert_eq!(rig.targets.plan_computations() - before, expected);
        let walk = fresh(&rig, &specs);
        assert_eq!(planned.passes, walk.passes);
        assert_eq!(planned.features, walk.features);
        assert_eq!(planned.table(), walk.table());
        let reader = &planned.passes[usize::from(has_writer)];
        assert_eq!(reader.entry(), draw().entry());
        let color = reader.color.as_ref().unwrap().load;
        let depth = reader.depth.as_ref().unwrap().load;
        if has_writer {
            assert_eq!(color, AttachmentLoad::Load);
            assert_eq!(depth, AttachmentLoad::Load);
        } else {
            assert_eq!(color, AttachmentLoad::ClearColor(wgpu::Color::BLACK));
            assert_eq!(depth, AttachmentLoad::ClearDepth(1.0));
        }
        assert_eq!(schedule(&rig, &planned), Ok(()));
    }
}

#[test]
fn a_reader_planned_from_the_memo_after_its_producer_left_the_frame_schedules() {
    let rig = Rig::new();
    // Frame 1: nothing has written the index, so the frame fills it before drawing with it.
    assert_eq!(frame(&rig, &[fill(), draw()], "frame 1"), 2);
    rig.submit_index_write();
    // Frame 2: the index is kept, so the frame only draws, reading what frame 1 left.
    assert_eq!(frame(&rig, &[draw()], "frame 2"), 1);
    // Frame 3: nothing changed, so the draw is the memo's plan of frame 2.
    assert_eq!(frame(&rig, &[draw()], "frame 3"), 0, "frame 3 replanned");
}

#[test]
fn a_retained_read_matches_the_uncached_walk_to_the_last_entry() {
    let rig = Rig::new();
    // Frame 1 fills the index and draws with it; frame 2 reads what it left.
    assert_eq!(frame(&rig, &[fill(), draw()], "frame 1"), 2);
    rig.submit_index_write();
    assert_eq!(frame(&rig, &[draw()], "frame 2"), 1);
    // The warm frame is the memo's own, row by row against the uncached walk.
    let before = rig.targets.plan_computations();
    let warm = memoized(&rig, &[draw()]);
    assert_eq!(rig.targets.plan_computations(), before, "frame 3 replanned");
    let walk = fresh(&rig, &[draw()]);
    assert_eq!(warm.features, walk.features, "the feature passes");
    assert_eq!(warm.passes, walk.passes, "the pass list");
    assert_eq!(rows(&warm.views), rows(&walk.views), "the binding table");
    let index = warm
        .views
        .iter()
        .find(|view| view.resource() == INDEX)
        .expect("the warm frame binds the index");
    assert!(index.retained(), "a submitted write is declared kept");
    assert_eq!(
        index.texture(),
        &rig.targets.texture(INDEX.name).unwrap(),
        "the view selects the target's own texture"
    );
}

#[test]
fn an_unchanged_store_replaces_nothing_and_recomputes_nothing() {
    let rig = Rig::new();
    // The first frame's tables and views, then the same frame again: every row identical.
    let first = memoized(&rig, &[fill(), draw()]);
    let second = memoized(&rig, &[fill(), draw()]);
    assert_eq!(rows(&first.views), rows(&second.views));
    assert_eq!(first.features, second.features);
    assert_eq!(first.passes, second.passes);
    let walk = fresh(&rig, &[fill(), draw()]);
    assert_eq!(rows(&first.views), rows(&walk.views));
    assert_eq!(
        rig.targets.plan_computations(),
        2,
        "the second frame computed nothing"
    );
}
