//! Compute passes in the frame's pass list, on wgpu's no-op device: how the frame validates them
//! with the render passes around them, and that the executor records the compute work staged for
//! one at its place among the passes, refusing by name what does not fit the plan.
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use worldrunner_render_gpu::submission::SubmissionAuthority;

use crate::game_pass_test_support::declaration;
use crate::{
    AttachmentDeclaration, AttachmentLoad, AttachmentView, BorrowedFeature, CopyOutput,
    DrawContext, FeatureDeclaration, FeaturePass, FrameConfig, FrameError, FramePlan,
    PassDeclaration, PassEntry, PassSlot, PostChain, PrepareContext, PreparedAccess,
    PreparedCommands, PreparedCompute, PreparedFeature, PreparedRefusal, PreparedWrite,
    ResourceRef, Resources, StorageWrite,
};

use crate::game_pass_test_support::game_slot;

const SIZE: [u32; 2] = [8, 8];
const FLOAT: wgpu::TextureFormat = wgpu::TextureFormat::R32Float;
const SEED: ResourceRef = ResourceRef::new("seed");
const OUT: ResourceRef = ResourceRef::new("out");
/// A texture a pass may render into and sample, and no kernel write.
const PLAIN: ResourceRef = ResourceRef::new("plain");
const WRITER: PassEntry = PassEntry::new(game_slot("under-opaque", 0));
const COMPUTE: PassEntry = PassEntry::new(game_slot("over-opaque", 0));
const READER: PassEntry = PassEntry::new(game_slot("over-transparency", 0));

/// Mip `mip` of the three-mip chain kernels write.
const fn chain(mip: u32) -> ResourceRef {
    ResourceRef {
        mip,
        ..ResourceRef::new("chain")
    }
}

fn extent(mip: u32) -> [u32; 2] {
    [SIZE[0] >> mip, SIZE[1] >> mip]
}

type Log = Arc<parking_lot::RwLock<Vec<String>>>;

struct Rig {
    device: wgpu::Device,
    queue: wgpu::Queue,
    seed: wgpu::Texture,
    chain: wgpu::Texture,
    out: wgpu::Texture,
    plain: wgpu::Texture,
}

impl Rig {
    fn new() -> Self {
        let (device, queue) = wgpu::Device::noop(&wgpu::DeviceDescriptor::default());
        let texture = |label, mips, usage| {
            device.create_texture(&wgpu::TextureDescriptor {
                label: Some(label),
                size: wgpu::Extent3d {
                    width: SIZE[0],
                    height: SIZE[1],
                    depth_or_array_layers: 1,
                },
                mip_level_count: mips,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: FLOAT,
                usage,
                view_formats: &[],
            })
        };
        let attachment =
            wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING;
        let storage = wgpu::TextureUsages::STORAGE_BINDING | wgpu::TextureUsages::TEXTURE_BINDING;
        Self {
            seed: texture("seed", 1, attachment),
            chain: texture("chain", 3, storage),
            out: texture("out", 1, attachment),
            plain: texture("plain", 1, attachment),
            device,
            queue,
        }
    }

    fn views(&self) -> Vec<AttachmentView> {
        let mut views = vec![
            AttachmentView::new(SEED, &self.seed).unwrap(),
            AttachmentView::new(OUT, &self.out).unwrap(),
            AttachmentView::new(PLAIN, &self.plain).unwrap(),
        ];
        views.extend((0..3).map(|mip| AttachmentView::new(chain(mip), &self.chain).unwrap()));
        views
    }
}

fn color(resource: ResourceRef) -> AttachmentDeclaration {
    AttachmentDeclaration {
        resource,
        format: FLOAT,
        size: SIZE,
        samples: 1,
        load: AttachmentLoad::ClearColor(wgpu::Color::TRANSPARENT),
        store: wgpu::StoreOp::Store,
        read_only: false,
    }
}

fn render(entry: PassEntry, target: ResourceRef) -> PassDeclaration {
    let mut pass = PassDeclaration::nth(entry.slot(), entry.occurrence());
    if let PassSlot::Game(id) = entry.slot() {
        let state = match id.pass {
            "under-opaque" => crate::FrameState::UnderOpaque,
            "over-opaque" => crate::FrameState::OverOpaque,
            _ => crate::FrameState::OverTransparency,
        };
        pass.game = declaration(id.pass, id.index, state).game;
    }
    pass.color = Some(color(target));
    pass
}

fn compute(writes: &[ResourceRef]) -> PassDeclaration {
    let writes = writes
        .iter()
        .map(|resource| StorageWrite::new(*resource, FLOAT, extent(resource.mip)))
        .collect();
    let mut pass = PassDeclaration::compute_pass(COMPUTE.slot(), COMPUTE.occurrence(), writes);
    pass.game = declaration("over-opaque", 0, crate::FrameState::OverOpaque).game;
    pass
}

fn feature(entry: PassEntry, reads: &[ResourceRef], colour: bool) -> FeatureDeclaration {
    let mut pass = FeaturePass::nth(entry.slot(), entry.occurrence());
    pass.reads = reads.to_vec();
    pass.color_format = colour.then_some(FLOAT);
    FeatureDeclaration {
        passes: vec![pass],
        effects: Vec::new(),
    }
}

/// A render pass writes the seed, a compute pass reads it and writes the chain's three mips, and
/// a render pass samples the chain's last mip.
fn frame() -> (Vec<PassDeclaration>, Vec<FeatureDeclaration>) {
    (
        vec![
            render(WRITER, SEED),
            compute(&[chain(0), chain(1), chain(2)]),
            render(READER, OUT),
        ],
        vec![
            feature(WRITER, &[], true),
            feature(COMPUTE, &[SEED], false),
            feature(READER, &[chain(2)], true),
        ],
    )
}

fn validate(
    rig: &Rig,
    passes: &[PassDeclaration],
    features: &[FeatureDeclaration],
) -> Result<(), FrameError> {
    crate::frame::validate_plan(passes, features, &[], &rig.views())
}

#[test]
fn a_pass_leaves_written_what_it_attaches_and_what_it_writes_through_storage_images() {
    let (passes, _) = frame();
    assert_eq!(passes[0].written(), [(SEED, true)]);
    assert_eq!(
        passes[1].written(),
        [(chain(0), true), (chain(1), true), (chain(2), true)]
    );
    assert!(passes[0].storage_writes().is_empty());
}

#[test]
fn a_compute_pass_between_two_render_passes_validates() {
    let rig = Rig::new();
    let (passes, features) = frame();
    assert_eq!(validate(&rig, &passes, &features), Ok(()));
}

#[test]
fn a_compute_pass_that_reads_what_no_earlier_pass_wrote_is_missing_its_producer() {
    let rig = Rig::new();
    let (mut passes, features) = frame();
    passes.swap(0, 1);
    assert_eq!(
        validate(&rig, &passes, &features),
        Err(FrameError::MissingProducer(SEED))
    );
}

#[test]
fn a_render_pass_before_the_compute_pass_cannot_read_what_it_writes() {
    let rig = Rig::new();
    let (mut passes, features) = frame();
    passes.swap(1, 2);
    assert_eq!(
        validate(&rig, &passes, &features),
        Err(FrameError::MissingProducer(chain(2)))
    );
}

#[test]
fn a_compute_pass_with_an_attachment_is_refused() {
    let rig = Rig::new();
    let (mut passes, features) = frame();
    passes[1].color = Some(color(PLAIN));
    assert_eq!(
        validate(&rig, &passes, &features),
        Err(FrameError::AttachmentContract(COMPUTE))
    );
}

#[test]
fn a_feature_that_declares_attachment_formats_in_a_compute_pass_is_refused() {
    let rig = Rig::new();
    let (passes, mut features) = frame();
    features[1] = feature(COMPUTE, &[SEED], true);
    assert_eq!(
        validate(&rig, &passes, &features),
        Err(FrameError::AttachmentContract(COMPUTE))
    );
}

#[test]
fn a_compute_pass_that_reads_a_level_it_writes_is_refused() {
    let rig = Rig::new();
    let (passes, mut features) = frame();
    features[1] = feature(COMPUTE, &[SEED, chain(1)], false);
    assert_eq!(
        validate(&rig, &passes, &features),
        Err(FrameError::AttachmentHazard(chain(1)))
    );
}

#[test]
fn a_level_a_compute_pass_names_twice_is_refused() {
    let rig = Rig::new();
    let (mut passes, features) = frame();
    passes[1] = compute(&[chain(0), chain(1), chain(2), chain(1)]);
    assert_eq!(
        validate(&rig, &passes, &features),
        Err(FrameError::AttachmentHazard(chain(1)))
    );
}

#[test]
fn a_storage_write_of_a_texture_without_storage_binding_is_refused() {
    let rig = Rig::new();
    let (mut passes, features) = frame();
    passes[1] = compute(&[chain(0), chain(1), chain(2), PLAIN]);
    assert_eq!(
        validate(&rig, &passes, &features),
        Err(FrameError::AttachmentView(PLAIN))
    );
}

#[test]
fn a_render_pass_cannot_attach_what_a_compute_pass_writes_without_loading_it() {
    let rig = Rig::new();
    let (mut passes, features) = frame();
    passes.push(render(
        PassEntry::new(game_slot("over-transparency", 1)),
        chain(0),
    ));
    assert_eq!(
        validate(&rig, &passes, &features),
        Err(FrameError::AttachmentHazard(chain(0)))
    );
}

/// What the compute feature stages for one item.
#[derive(Clone)]
struct Item {
    entry: PassEntry,
    label: &'static str,
    reads: Vec<ResourceRef>,
    writes: Vec<ResourceRef>,
    /// Whether the commands have a compute form.
    compute: bool,
    /// The levels the commands report writing, when not `writes`.
    reported: Option<Vec<ResourceRef>>,
    fail: bool,
}

impl Item {
    fn new(label: &'static str, reads: &[ResourceRef], writes: &[ResourceRef]) -> Self {
        Self {
            entry: COMPUTE,
            label,
            reads: reads.to_vec(),
            writes: writes.to_vec(),
            compute: true,
            reported: None,
            fail: false,
        }
    }
}

#[derive(Debug, thiserror::Error)]
#[error("logged compute refusal")]
struct LoggedRefusal;

/// Commands that log their recording and report the chain mips they were staged as writing.
struct Logged {
    label: &'static str,
    log: Log,
    compute: bool,
    writes: Vec<PreparedWrite>,
    fail: bool,
}

impl PreparedCommands for Logged {
    fn writes(&self) -> Vec<PreparedWrite> {
        self.writes.clone()
    }

    fn retain(&self, _encoder: &wgpu::CommandEncoder) -> Result<(), PreparedRefusal> {
        Ok(())
    }

    fn record(
        &self,
        _encoder: &mut wgpu::CommandEncoder,
        label: &str,
    ) -> Result<(), PreparedRefusal> {
        self.log.write().push(format!("outside a pass: {label}"));
        Ok(())
    }

    fn compute(&self) -> Option<&dyn PreparedCompute> {
        self.compute.then_some(self as &dyn PreparedCompute)
    }
}

impl PreparedCompute for Logged {
    fn check(&self) -> Result<(), PreparedRefusal> {
        if self.fail {
            return Err(PreparedRefusal::new(LoggedRefusal));
        }
        Ok(())
    }

    fn record_in_pass(&self, _pass: &mut wgpu::ComputePass<'_>, label: &str) {
        assert_eq!(label, self.label);
        self.log.write().push(format!("compute: {label}"));
    }
}

/// A feature that logs its draws, and stages `items` while it prepares.
struct Feature {
    name: &'static str,
    log: Log,
    commits: Arc<AtomicUsize>,
    items: Vec<Item>,
    chain: wgpu::Texture,
}

impl PreparedFeature for Feature {
    fn prepare(&mut self, context: &mut PrepareContext<'_>) -> Result<(), FrameError> {
        for item in &self.items {
            let commands = Logged {
                label: item.label,
                log: self.log.clone(),
                compute: item.compute,
                fail: item.fail,
                writes: item
                    .reported
                    .as_ref()
                    .unwrap_or(&item.writes)
                    .iter()
                    .map(|resource| PreparedWrite::layer(&self.chain, resource.mip, 0))
                    .collect(),
            };
            let access = PreparedAccess {
                reads: &item.reads,
                writes: &item.writes,
            };
            context.record_in_compute_pass(item.entry, item.label, access, Box::new(commands))?;
        }
        Ok(())
    }

    fn draw(&self, _context: &DrawContext, _pass: &mut wgpu::RenderPass<'_>) -> crate::DrawRecord {
        self.log.write().push(format!("draw: {}", self.name));
        crate::DrawRecord::none()
    }

    fn commit(&mut self, _context: &mut PrepareContext<'_>) {
        self.commits.fetch_add(1, Ordering::SeqCst);
    }
}

/// What the executor said, the log of what was recorded, in order, and how many features committed.
type Ran = (Result<(), FrameError>, Vec<String>, usize);

fn post_chain(rig: &Rig) -> PostChain<CopyOutput> {
    let output = wgpu::TextureFormat::Rgba8Unorm;
    PostChain::new(
        &rig.device,
        &worldrunner_render_gpu::census::MemoryCensus::new(),
        FrameConfig::new(SIZE, output, 1),
        Resources::default(),
        CopyOutput::new(&rig.device, output),
        crate::SceneDepth::Independent,
    )
    .unwrap()
}

/// The features of `frame()`: the writer, the one that stages `items`, and the reader.
fn prepared_features(
    rig: &Rig,
    log: &Log,
    commits: &Arc<AtomicUsize>,
    items: Vec<Item>,
) -> [Feature; 3] {
    let feature = |name, items| Feature {
        name,
        log: log.clone(),
        commits: commits.clone(),
        items,
        chain: rig.chain.clone(),
    };
    [
        feature("writer", Vec::new()),
        feature("stager", items),
        feature("reader", Vec::new()),
    ]
}

fn borrow(
    declarations: Vec<FeatureDeclaration>,
    prepared: &mut [Feature; 3],
) -> Vec<BorrowedFeature<'_>> {
    declarations
        .into_iter()
        .zip(prepared)
        .map(|(declaration, prepared)| BorrowedFeature {
            declaration,
            prepared,
        })
        .collect()
}

/// Encodes `frame()` with the compute feature staging `items`.
fn run(items: Vec<Item>) -> Ran {
    let [ran] = run_frames([items]);
    ran
}

/// Encodes `frame()` once for each of `frames` with one chain, the compute feature staging that
/// frame's items. Each frame's encoder is dropped before the next begins.
fn run_frames<const N: usize>(frames: [Vec<Item>; N]) -> [Ran; N] {
    let rig = Rig::new();
    let mut chain = post_chain(&rig);
    let authority = SubmissionAuthority::new(rig.queue.clone());
    let views = rig.views();
    frames.map(|items| {
        let (passes, declarations) = frame();
        let (log, commits) = (Log::default(), Arc::new(AtomicUsize::new(0)));
        let mut prepared = prepared_features(&rig, &log, &commits, items);
        let mut encoder = authority.begin(&rig.device).unwrap();
        let result = chain.encode_geometry(
            &rig.device,
            &mut encoder,
            &FramePlan {
                entries: crate::FrameEntries::Declared(&passes),
                views: &views,
                requested: &[],
            },
            &mut borrow(declarations, &mut prepared),
        );
        let logged = log.read().clone();
        (result, logged, commits.load(Ordering::SeqCst))
    })
}

/// The three dispatches of the chain: mip 0 from the seed, then each mip from the one before.
fn dispatches() -> Vec<Item> {
    vec![
        Item::new("mip 0", &[SEED], &[chain(0)]),
        Item::new("mip 1", &[chain(0)], &[chain(1)]),
        Item::new("mip 2", &[chain(1)], &[chain(2)]),
    ]
}

const RECORDED: [&str; 5] = [
    "draw: writer",
    "compute: mip 0",
    "compute: mip 1",
    "compute: mip 2",
    "draw: reader",
];

#[test]
fn the_work_staged_for_a_compute_pass_is_recorded_between_the_passes_around_it() {
    let (result, log, commits) = run(dispatches());
    assert_eq!(result, Ok(()));
    assert_eq!(commits, 3);
    assert_eq!(log, RECORDED);
}

#[test]
fn an_own_compute_pass_refusal_names_its_owner() {
    let mut items = dispatches();
    items[1].fail = true;
    let (result, log, commits) = run(items);
    let Err(FrameError::PreparedRefused { label, refusal }) = result else {
        panic!("compute item did not refuse: {result:?}");
    };
    assert_eq!(label, "mip 1");
    assert!(refusal.downcast_ref::<LoggedRefusal>().is_some());
    assert_eq!(commits, 0, "no feature committed after refusal");
    assert!(
        !log.iter().any(|entry| entry.starts_with("draw:")),
        "no render pass was recorded: {log:?}"
    );
}

#[test]
fn the_frame_after_a_compute_pass_refusal_commits_once_and_records_in_order() {
    let mut refusing = dispatches();
    refusing[1].fail = true;
    let [(refused, _, commits), (retried, log, retry_commits)] =
        run_frames([refusing, dispatches()]);
    assert!(
        matches!(
            refused,
            Err(FrameError::PreparedRefused { label: "mip 1", .. })
        ),
        "{refused:?}"
    );
    assert_eq!(commits, 0, "no feature of the refused frame committed");
    assert_eq!(retried, Ok(()));
    assert_eq!(retry_commits, 3, "each feature committed once");
    assert_eq!(log, RECORDED);
}

#[test]
fn work_staged_for_a_render_pass_or_an_entry_the_plan_lacks_is_refused_by_name() {
    let mut item = dispatches().remove(0);
    item.entry = WRITER;
    let (result, log, _) = run(vec![item.clone()]);
    assert_eq!(
        result,
        Err(FrameError::NotComputePass {
            label: "mip 0",
            entry: WRITER
        })
    );
    assert!(log.is_empty(), "nothing recorded: {log:?}");
    let missing = PassEntry::new(game_slot("over-opaque", 7));
    item.entry = missing;
    assert_eq!(run(vec![item]).0, Err(FrameError::MissingPass(missing)));
}

#[test]
fn commands_without_a_compute_form_are_refused_by_name() {
    let mut items = dispatches();
    items[1].compute = false;
    assert_eq!(
        run(items).0,
        Err(FrameError::NotComputeWork {
            label: "mip 1",
            entry: COMPUTE
        })
    );
}

#[test]
fn a_level_the_pass_does_not_declare_is_an_unplanned_write() {
    let mut items = dispatches();
    items[2].writes = vec![SEED];
    assert_eq!(run(items).0, Err(FrameError::UnplannedWrite(SEED)));
}

#[test]
fn a_declared_level_no_item_writes_is_an_unstaged_write() {
    let mut items = dispatches();
    items.pop();
    assert_eq!(run(items).0, Err(FrameError::UnstagedWrite(chain(2))));
}

#[test]
fn a_read_of_a_level_no_earlier_item_of_the_pass_wrote_has_no_producer() {
    let mut items = dispatches();
    items.swap(1, 2);
    assert_eq!(run(items).0, Err(FrameError::MissingProducer(chain(1))));
}

#[test]
fn an_item_that_reads_the_level_it_writes_is_refused() {
    let mut items = dispatches();
    items[1].reads.push(chain(1));
    assert_eq!(run(items).0, Err(FrameError::AttachmentHazard(chain(1))));
}

#[test]
fn several_items_may_write_one_level_of_the_pass() {
    let mut items = dispatches();
    items.push(Item::new("mip 1 again", &[chain(0)], &[chain(1)]));
    let (result, log, commits) = run(items);
    assert_eq!(result, Ok(()));
    assert_eq!(commits, 3);
    assert_eq!(log[4], "compute: mip 1 again");
}

#[test]
fn an_item_whose_commands_write_another_level_than_it_declares_is_refused() {
    let mut items = dispatches();
    items[1].reported = Some(vec![chain(2)]);
    assert_eq!(
        run(items).0,
        Err(FrameError::PreparedWriteMismatch {
            label: "mip 1",
            declared: vec![chain(1)],
            written: vec![chain(2)],
        })
    );
}

#[path = "compute_capture_tests.rs"]
mod capture;
