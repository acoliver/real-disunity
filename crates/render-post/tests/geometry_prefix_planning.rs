use std::cell::Cell;
use std::sync::atomic::{AtomicUsize, Ordering};
use worldrunner_render_gpu::{device::DeviceRequirements, test_support::TestGpu};
use worldrunner_render_post::*;

const FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8Unorm;
const SIZE: [u32; 2] = [8, 8];

struct Noop;

impl PreparedFeature for Noop {
    fn prepare(&mut self, _: &mut PrepareContext<'_>) -> Result<(), FrameError> {
        Ok(())
    }

    fn draw(&self, _: &DrawContext, _: &mut wgpu::RenderPass<'_>) -> DrawRecord {
        DrawRecord::none()
    }
}

struct Planner {
    original: AttachmentView,
    temporary: AttachmentView,
    owned: AttachmentView,
    appended: AttachmentView,
    fail: Option<std::rc::Rc<Cell<bool>>>,
    pass: Option<PassEntry>,
}

impl FrameFeature for Planner {
    fn declare(&self) -> FeatureDeclaration {
        self.pass.map_or(
            FeatureDeclaration {
                passes: Vec::new(),
                effects: Vec::new(),
            },
            |entry| FeatureDeclaration {
                passes: vec![FeaturePass::nth(entry.slot(), entry.occurrence())],
                effects: Vec::new(),
            },
        )
    }

    fn plan(
        &self,
        passes: &mut Vec<PassDeclaration>,
        views: &mut PlanningViews<'_>,
    ) -> Result<FeatureDeclaration, FrameError> {
        if self.fail.as_ref().is_some_and(|fail| fail.get()) {
            return Err(FrameError::UnsupportedEffect("planner failure"));
        }
        if let Some(entry) = self.pass {
            assert!(views.iter().any(|view| {
                view.resource() == self.original.resource()
                    && view.texture() == self.original.texture()
                    && !view.prepared_contents()
            }));
            assert!(!views.iter().any(|view| {
                view.resource() == self.temporary.resource()
                    || view.resource() == self.owned.resource()
            }));
            views.mark_prepared(self.owned.clone());
            views.extend_checked(vec![self.temporary.clone(), self.appended.clone()])?;
            let mut owned_pass = PassDeclaration::nth(entry.slot(), entry.occurrence());
            owned_pass.color = Some(AttachmentDeclaration {
                resource: self.owned.resource(),
                format: FORMAT,
                size: SIZE,
                samples: 1,
                load: AttachmentLoad::Load,
                store: wgpu::StoreOp::Store,
                read_only: false,
            });
            passes.push(owned_pass);
            return Ok(self.declare());
        }
        views.extend_checked(vec![self.temporary.clone()])?;
        views.mark_prepared(self.original.clone());
        views.push(self.owned.clone());
        Ok(self.declare())
    }

    fn build(&self, _: &BuildContext<'_>) -> Result<Box<dyn PreparedFeature>, FrameError> {
        Ok(Box::new(Noop))
    }
}

struct FixtureViews {
    original: AttachmentView,
    temporary: AttachmentView,
    owned: AttachmentView,
    appended: AttachmentView,
}

impl FixtureViews {
    fn new(device: &wgpu::Device, names: [&'static str; 4]) -> Self {
        let [original, temporary, owned, appended] = names;
        Self {
            original: view(device, original),
            temporary: view(device, temporary),
            owned: view(device, owned),
            appended: view(device, appended),
        }
    }

    fn planner(&self, pass: Option<PassEntry>, fail: Option<std::rc::Rc<Cell<bool>>>) -> Planner {
        planner(
            self.original.clone(),
            self.temporary.clone(),
            self.owned.clone(),
            self.appended.clone(),
            fail,
            pass,
        )
    }
}

fn register_prefix_pair(
    chain: &mut PostChain<CopyOutput>,
    device: &wgpu::Device,
    views: &FixtureViews,
    fail: Option<std::rc::Rc<Cell<bool>>>,
    entry: PassEntry,
) {
    chain
        .register_prefix(device, Box::new(views.planner(None, None)))
        .unwrap();
    chain
        .register_prefix(device, Box::new(views.planner(Some(entry), fail)))
        .unwrap();
}

fn view(device: &wgpu::Device, name: &'static str) -> AttachmentView {
    let resource = ResourceRef::new(name);
    let texture = color_texture(device, name, SIZE, FORMAT);
    AttachmentView::new(resource, &texture).unwrap()
}

fn make_chain(device: &wgpu::Device) -> PostChain<CopyOutput> {
    PostChain::new(
        device,
        &worldrunner_render_gpu::census::MemoryCensus::new(),
        FrameConfig::new(SIZE, FORMAT, 1),
        Resources::default(),
        CopyOutput::new(device, FORMAT),
        SceneDepth::Independent,
    )
    .unwrap()
}

fn planner(
    original: AttachmentView,
    temporary: AttachmentView,
    owned: AttachmentView,
    appended: AttachmentView,
    fail: Option<std::rc::Rc<Cell<bool>>>,
    pass: Option<PassEntry>,
) -> Planner {
    Planner {
        original,
        temporary,
        owned,
        appended,
        fail,
        pass,
    }
}

#[test]
fn passless_prefix_views_are_rolled_back_before_the_next_participant() {
    let gpu = TestGpu::shared(&DeviceRequirements::default()).unwrap();
    let mut chain = make_chain(&gpu.device);
    let views = FixtureViews::new(&gpu.device, ["original", "temporary", "owned", "appended"]);
    register_prefix_pair(
        &mut chain,
        &gpu.device,
        &views,
        None,
        PassEntry::new(PassSlot::Opaque),
    );
    let mut table = vec![views.original.clone()];
    let mut passes = Vec::new();
    chain.plan_prefix_features(&mut passes, &mut table).unwrap();

    assert_eq!(table.len(), 4);
    assert_eq!(table[0].resource(), views.original.resource());
    assert_eq!(table[0].texture(), views.original.texture());
    assert_eq!(table[1].resource(), views.owned.resource());
    assert_eq!(table[2].resource(), views.temporary.resource());
    assert_eq!(table[3].resource(), views.appended.resource());
    assert_eq!(
        table
            .iter()
            .map(AttachmentView::prepared_contents)
            .collect::<Vec<_>>(),
        [false, true, false, false]
    );
    assert_eq!(passes.len(), 1);
    assert!(chain.has_prefix_plan());
}

#[test]
fn planning_error_clears_the_retained_prefix() {
    let gpu = TestGpu::shared(&DeviceRequirements::default()).unwrap();
    let mut chain = make_chain(&gpu.device);
    let views = FixtureViews::new(
        &gpu.device,
        [
            "error-original",
            "error-temp",
            "error-owned",
            "error-appended",
        ],
    );
    let fail = std::rc::Rc::new(Cell::new(false));
    register_prefix_pair(
        &mut chain,
        &gpu.device,
        &views,
        Some(fail.clone()),
        PassEntry::new(PassSlot::Opaque),
    );
    chain
        .plan_prefix_features(&mut Vec::new(), &mut vec![views.original.clone()])
        .unwrap();
    assert!(chain.has_prefix_plan());

    fail.set(true);
    assert_eq!(
        chain.plan_prefix_features(&mut Vec::new(), &mut vec![views.original.clone()]),
        Err(FrameError::UnsupportedEffect("planner failure"))
    );
    assert!(!chain.has_prefix_plan());
}

#[test]
fn normal_planning_keeps_passless_prepared_access() {
    let gpu = TestGpu::shared(&DeviceRequirements::default()).unwrap();
    let mut chain = make_chain(&gpu.device);
    let views = FixtureViews::new(
        &gpu.device,
        [
            "normal-original",
            "normal-temp",
            "normal-owned",
            "normal-appended",
        ],
    );
    chain
        .register(&gpu.device, Box::new(views.planner(None, None)))
        .unwrap();
    let mut table = vec![views.original.clone()];
    let declarations = chain.plan_features(&mut Vec::new(), &mut table).unwrap();
    assert!(declarations[0].passes.is_empty());
    assert_eq!(
        table
            .iter()
            .map(AttachmentView::resource)
            .collect::<Vec<_>>(),
        [&views.original, &views.temporary, &views.owned].map(AttachmentView::resource)
    );
    assert_eq!(
        table
            .iter()
            .map(AttachmentView::prepared_contents)
            .collect::<Vec<_>>(),
        [true, false, false]
    );
}

struct PreparedTextureWrite {
    texture: wgpu::Texture,
}

impl PreparedCommands for PreparedTextureWrite {
    fn writes(&self) -> Vec<PreparedWrite> {
        vec![PreparedWrite::layer(&self.texture, 0, 0)]
    }

    fn retain(&self, _: &wgpu::CommandEncoder) -> Result<(), PreparedRefusal> {
        Ok(())
    }

    fn record(&self, _: &mut wgpu::CommandEncoder, _: &str) -> Result<(), PreparedRefusal> {
        Ok(())
    }
}

fn prepared_texture(device: &wgpu::Device) -> (ResourceRef, wgpu::Texture, AttachmentView) {
    let resource = ResourceRef::new("prepared prefix resource");
    let texture = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("prepared prefix resource"),
        size: wgpu::Extent3d {
            width: SIZE[0],
            height: SIZE[1],
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: FORMAT,
        usage: wgpu::TextureUsages::COPY_DST | wgpu::TextureUsages::TEXTURE_BINDING,
        view_formats: &[],
    });
    let view = AttachmentView::new(resource, &texture)
        .unwrap()
        .with_prepared_contents();
    (resource, texture, view)
}

fn color_pass(
    device: &wgpu::Device,
    name: &'static str,
    entry: PassEntry,
) -> (PassDeclaration, AttachmentView) {
    let target = view(device, name);
    let mut pass = PassDeclaration::nth(entry.slot(), entry.occurrence());
    pass.color = Some(AttachmentDeclaration {
        resource: target.resource(),
        format: FORMAT,
        size: SIZE,
        samples: 1,
        load: AttachmentLoad::ClearColor(wgpu::Color::BLACK),
        store: wgpu::StoreOp::Store,
        read_only: false,
    });
    (pass, target)
}

#[derive(Clone, Copy)]
enum InheritedWrite {
    Observe,
    Repeat,
    Ignore,
    Once,
}

struct PreparedProbe {
    resource: ResourceRef,
    texture: wgpu::Texture,
    behavior: InheritedWrite,
    observed: std::sync::Arc<AtomicUsize>,
    writes: std::sync::Arc<AtomicUsize>,
    draws: std::sync::Arc<AtomicUsize>,
}

impl PreparedProbe {
    fn prepare_write(&self, context: &mut PrepareContext<'_>) -> Result<(), FrameError> {
        context.record_prepared(
            "prefix prepared write",
            PreparedAccess {
                reads: &[],
                writes: &[self.resource],
            },
            Box::new(PreparedTextureWrite {
                texture: self.texture.clone(),
            }),
        )
    }
}

impl PreparedFeature for PreparedProbe {
    fn prepare(&mut self, context: &mut PrepareContext<'_>) -> Result<(), FrameError> {
        let present = context.prepared_contains(self.resource);
        self.observed.store(usize::from(present), Ordering::SeqCst);
        if matches!(self.behavior, InheritedWrite::Repeat)
            || matches!(self.behavior, InheritedWrite::Once) && !present
        {
            self.prepare_write(context)?;
            self.writes.fetch_add(1, Ordering::SeqCst);
        }
        Ok(())
    }

    fn draw(&self, _: &DrawContext, _: &mut wgpu::RenderPass<'_>) -> DrawRecord {
        self.draws.fetch_add(1, Ordering::SeqCst);
        DrawRecord::none()
    }
}

fn probe(
    resource: ResourceRef,
    texture: &wgpu::Texture,
    behavior: InheritedWrite,
    observed: &std::sync::Arc<AtomicUsize>,
    writes: &std::sync::Arc<AtomicUsize>,
    draws: &std::sync::Arc<AtomicUsize>,
) -> PreparedProbe {
    PreparedProbe {
        resource,
        texture: texture.clone(),
        behavior,
        observed: observed.clone(),
        writes: writes.clone(),
        draws: draws.clone(),
    }
}

struct PrefixFixture<'a> {
    device: &'a wgpu::Device,
    resource: ResourceRef,
    texture: wgpu::Texture,
    prepared: AttachmentView,
    prefix: PassDeclaration,
    target: AttachmentView,
}

fn prefix_fixture(device: &wgpu::Device) -> PrefixFixture<'_> {
    let (resource, texture, prepared) = prepared_texture(device);
    let (prefix, target) = color_pass(
        device,
        "prefix attachment",
        PassEntry::new(PassSlot::Opaque),
    );
    PrefixFixture {
        device,
        resource,
        texture,
        prepared,
        prefix,
        target,
    }
}

fn encode_prefix_write(
    chain: &mut PostChain<CopyOutput>,
    encoder: &mut wgpu::CommandEncoder,
    fixture: &PrefixFixture<'_>,
) {
    let observed = std::sync::Arc::new(AtomicUsize::new(0));
    let writes = std::sync::Arc::new(AtomicUsize::new(0));
    let draws = std::sync::Arc::new(AtomicUsize::new(0));
    let mut writer = probe(
        fixture.resource,
        &fixture.texture,
        InheritedWrite::Once,
        &observed,
        &writes,
        &draws,
    );
    let views = [fixture.target.clone(), fixture.prepared.clone()];
    chain
        .encode_geometry_prefix(
            fixture.device,
            encoder,
            &FramePlan {
                entries: FrameEntries::Declared(std::slice::from_ref(&fixture.prefix)),
                views: &views,
                requested: &[],
            },
            &mut [BorrowedFeature {
                declaration: FeatureDeclaration::new(fixture.prefix.slot),
                prepared: &mut writer,
            }],
        )
        .unwrap();
    assert_eq!(writes.load(Ordering::SeqCst), 1);
}

fn complete_with_probe(
    chain: &mut PostChain<CopyOutput>,
    encoder: &mut wgpu::CommandEncoder,
    passes: &[PassDeclaration],
    views: &[AttachmentView],
    fixture: &PrefixFixture<'_>,
    behavior: InheritedWrite,
) -> (Result<(), FrameError>, std::sync::Arc<AtomicUsize>) {
    // Zero means prepare ran and saw no prior write. A skipped probe must fail that control.
    let observed = std::sync::Arc::new(AtomicUsize::new(usize::MAX));
    let writes = std::sync::Arc::new(AtomicUsize::new(0));
    let draws = std::sync::Arc::new(AtomicUsize::new(0));
    let mut feature = probe(
        fixture.resource,
        &fixture.texture,
        behavior,
        &observed,
        &writes,
        &draws,
    );
    let entry = passes.last().unwrap().entry();
    let result = chain.encode_geometry(
        fixture.device,
        encoder,
        &FramePlan {
            entries: FrameEntries::Declared(passes),
            views,
            requested: &[],
        },
        &mut [BorrowedFeature {
            declaration: FeatureDeclaration {
                passes: vec![FeaturePass::nth(entry.slot(), entry.occurrence())],
                effects: Vec::new(),
            },
            prepared: &mut feature,
        }],
    );
    (result, observed)
}

#[test]
fn completing_feature_sees_the_prefix_prepared_write() {
    let gpu = TestGpu::shared(&DeviceRequirements::default()).unwrap();
    let mut chain = make_chain(&gpu.device);
    let fixture = prefix_fixture(&gpu.device);
    let (suffix, suffix_target) = color_pass(
        &gpu.device,
        "suffix attachment",
        PassEntry::nth(PassSlot::Opaque, 1),
    );
    let mut encoder =
        worldrunner_render_gpu::submission::SubmissionAuthority::new(gpu.queue.clone())
            .begin(&gpu.device)
            .unwrap();
    encode_prefix_write(&mut chain, &mut encoder, &fixture);
    let passes = [fixture.prefix.clone(), suffix];
    let views = [
        fixture.target.clone(),
        suffix_target,
        fixture.prepared.clone(),
    ];
    let (result, observed) = complete_with_probe(
        &mut chain,
        &mut encoder,
        &passes,
        &views,
        &fixture,
        InheritedWrite::Observe,
    );
    assert_eq!(result, Ok(()));
    assert_eq!(observed.load(Ordering::SeqCst), 1);
}

#[test]
fn completing_feature_cannot_repeat_a_prefix_prepared_write() {
    let gpu = TestGpu::shared(&DeviceRequirements::default()).unwrap();
    let mut chain = make_chain(&gpu.device);
    let fixture = prefix_fixture(&gpu.device);
    let (suffix, suffix_target) = color_pass(
        &gpu.device,
        "suffix attachment",
        PassEntry::nth(PassSlot::Opaque, 1),
    );
    let mut encoder =
        worldrunner_render_gpu::submission::SubmissionAuthority::new(gpu.queue.clone())
            .begin(&gpu.device)
            .unwrap();
    encode_prefix_write(&mut chain, &mut encoder, &fixture);
    let passes = [fixture.prefix.clone(), suffix];
    let views = [
        fixture.target.clone(),
        suffix_target,
        fixture.prepared.clone(),
    ];
    let (result, _) = complete_with_probe(
        &mut chain,
        &mut encoder,
        &passes,
        &views,
        &fixture,
        InheritedWrite::Repeat,
    );
    assert_eq!(
        result,
        Err(FrameError::RepeatedPreparedWrite(fixture.resource))
    );
}

#[test]
fn plain_view_of_a_prefix_written_resource_inherits_nothing() {
    let gpu = TestGpu::shared(&DeviceRequirements::default()).unwrap();
    let mut chain = make_chain(&gpu.device);
    let fixture = prefix_fixture(&gpu.device);
    let (suffix, suffix_target) = color_pass(
        &gpu.device,
        "suffix attachment",
        PassEntry::nth(PassSlot::Opaque, 1),
    );
    let mut encoder =
        worldrunner_render_gpu::submission::SubmissionAuthority::new(gpu.queue.clone())
            .begin(&gpu.device)
            .unwrap();
    encode_prefix_write(&mut chain, &mut encoder, &fixture);
    let plain = AttachmentView::new(fixture.resource, &fixture.texture).unwrap();
    let passes = [fixture.prefix.clone(), suffix];
    let views = [fixture.target.clone(), suffix_target, plain];
    let (result, observed) = complete_with_probe(
        &mut chain,
        &mut encoder,
        &passes,
        &views,
        &fixture,
        InheritedWrite::Ignore,
    );
    assert_eq!(result, Ok(()));
    assert_eq!(observed.load(Ordering::SeqCst), 0);
}

struct SplitWriter {
    first: PassEntry,
    later: PassEntry,
    resource: ResourceRef,
    texture: wgpu::Texture,
    writes: std::sync::Arc<AtomicUsize>,
    draws: std::sync::Arc<AtomicUsize>,
}

impl FrameFeature for SplitWriter {
    fn declare(&self) -> FeatureDeclaration {
        FeatureDeclaration {
            passes: [self.first, self.later]
                .into_iter()
                .map(|entry| FeaturePass::nth(entry.slot(), entry.occurrence()))
                .collect(),
            effects: Vec::new(),
        }
    }

    fn plan(
        &self,
        passes: &mut Vec<PassDeclaration>,
        _: &mut PlanningViews<'_>,
    ) -> Result<FeatureDeclaration, FrameError> {
        Ok(FeatureDeclaration {
            passes: passes
                .iter()
                .filter(|pass| pass.entry() == self.first || pass.entry() == self.later)
                .map(|pass| FeaturePass::nth(pass.slot, pass.occurrence))
                .collect(),
            effects: Vec::new(),
        })
    }

    fn build(&self, _: &BuildContext<'_>) -> Result<Box<dyn PreparedFeature>, FrameError> {
        let observed = std::sync::Arc::new(AtomicUsize::new(0));
        let writes = self.writes.clone();
        Ok(Box::new(PreparedProbe {
            resource: self.resource,
            texture: self.texture.clone(),
            behavior: InheritedWrite::Once,
            observed,
            writes,
            draws: self.draws.clone(),
        }))
    }
}

fn encode_split_frame(
    chain: &mut PostChain<CopyOutput>,
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    fixture: &PrefixFixture<'_>,
    later_pass: PassDeclaration,
    later_target: AttachmentView,
) -> Result<(), FrameError> {
    let mut prefix_passes = vec![fixture.prefix.clone()];
    let mut prefix_views = vec![fixture.target.clone(), fixture.prepared.clone()];
    chain.plan_prefix_features(&mut prefix_passes, &mut prefix_views)?;
    let mut encoder = worldrunner_render_gpu::submission::SubmissionAuthority::new(queue.clone())
        .begin(device)
        .unwrap();
    chain.encode_geometry_prefix(
        device,
        &mut encoder,
        &FramePlan {
            entries: FrameEntries::Declared(&prefix_passes),
            views: &prefix_views,
            requested: &[],
        },
        &mut [],
    )?;
    let mut passes = vec![fixture.prefix.clone(), later_pass];
    let mut views = vec![
        fixture.target.clone(),
        later_target,
        fixture.prepared.clone(),
    ];
    let declarations = chain.plan_features(&mut passes, &mut views)?;
    assert_eq!(declarations[0].passes.len(), 2);
    chain.encode_geometry(
        device,
        &mut encoder,
        &FramePlan {
            entries: FrameEntries::Declared(&passes),
            views: &views,
            requested: &[],
        },
        &mut [],
    )
}

#[test]
fn feature_split_across_the_prefix_stages_its_write_once() {
    let gpu = TestGpu::shared(&DeviceRequirements::default()).unwrap();
    let mut chain = make_chain(&gpu.device);
    let fixture = prefix_fixture(&gpu.device);
    let later = PassEntry::nth(PassSlot::Opaque, 1);
    let (later_pass, later_target) = color_pass(&gpu.device, "split suffix", later);
    let writes = std::sync::Arc::new(AtomicUsize::new(0));
    let draws = std::sync::Arc::new(AtomicUsize::new(0));
    chain
        .register_prefix(
            &gpu.device,
            Box::new(SplitWriter {
                first: fixture.prefix.entry(),
                later,
                resource: fixture.resource,
                texture: fixture.texture.clone(),
                writes: writes.clone(),
                draws: draws.clone(),
            }),
        )
        .unwrap();
    encode_split_frame(
        &mut chain,
        &gpu.device,
        &gpu.queue,
        &fixture,
        later_pass,
        later_target,
    )
    .unwrap();
    assert_eq!(writes.load(Ordering::SeqCst), 1);
    assert_eq!(draws.load(Ordering::SeqCst), 2);
}
