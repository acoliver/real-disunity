//! A memoized plan places a pass exactly as the planning walk does, across frames whose
//! producers change: the declaration, the feature pass and the views it adds to the frame's
//! binding table. A game fills a persistent target in the frames before a submitted frame has
//! written it, and samples it in every frame, as the Stranded terrain fills its index texture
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
    GamePlace, PassDeclaration, PassSlot, PlanningViews, PostChain, PrepareContext,
    PreparedFeature, ResourceRef, Resources, SceneDepth,
};

const COLOR: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8Unorm;
const DEPTH: wgpu::TextureFormat = wgpu::TextureFormat::Depth32Float;
const SIZE: [u32; 2] = [8, 8];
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

/// The producer: fills the index, planned only while no submitted frame has written it.
fn fill() -> GamePassSpec {
    GamePassSpec::new(GamePlace::BeforeOpaque, 0).writing([ColorOutput::Target(INDEX)])
}

/// The reader: draws the frame's colour with the index sampled, every frame.
fn draw() -> GamePassSpec {
    GamePassSpec::new(GamePlace::BeforeOpaque, 1)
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
        self.views
            .iter()
            .map(|view| {
                (
                    view.resource(),
                    view.retained(),
                    view.allocation_initialized(),
                    view.texture().clone(),
                )
            })
            .collect()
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
    let features = specs
        .iter()
        .map(|spec| place(&rig.targets, spec, &mut passes, &mut table).unwrap())
        .collect();
    forward_order(&mut passes);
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
            .plan_pass_uncached(spec, targets.source_pass(spec, passes)?)?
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
