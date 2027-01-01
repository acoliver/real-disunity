//! Which passes of a schedule count as able to continue the pass recorded before them.
use super::*;
use crate::contracts::encode_stats;
use crate::contracts::{
    AccessMode, BufferUse, BufferUseKind, CheckedView, DepthAttachment, PassJoins, RasterPass,
    ResourceLifetime, ResourceUse, Semantic, TextureRange, UseKind,
};
use crate::operations_draw_test_support::Rig;

/// Joinable passes, then passes split by work.
type Counts = (usize, usize);

fn rig() -> (Rig, wgpu::Queue) {
    let (device, queue) = wgpu::Device::noop(&wgpu::DeviceDescriptor::default());
    (Rig::with_device(device, queue.clone()), queue)
}

fn counts() -> Counts {
    let stats = encode_stats::take();
    (stats.passes_joinable, stats.passes_split_by_work)
}

fn programs(packet: &CompiledOperations) -> Vec<AuthoredEntry<'_>> {
    (0_u32..)
        .zip(packet.operations())
        .map(|(index, operation)| AuthoredEntry::Program {
            entry: PassEntry::nth(PassSlot::GameProgram, index),
            operation,
        })
        .collect()
}

fn record_entries(
    (rig, queue): (&Rig, &wgpu::Queue),
    packet: &CompiledOperations,
    entries: &[AuthoredEntry<'_>],
    views: &[AttachmentView],
    completed: &[PassEntry],
) -> Counts {
    let schedule = FrameEntries::Mixed {
        entries,
        imports: ProgramImports::from_packet(&rig.registry, packet),
    };
    let raster = crate::contracts::stock::compile_entries(
        &rig.device,
        crate::chain::Checks::Contract,
        &schedule.project(),
        views,
        &[],
        &mut rig.registry.clone(),
        &worldrunner_render_gpu::census::MemoryCensus::new(),
    )
    .unwrap();
    let authority = crate::test_authority(queue);
    let mut encoder = authority.begin(&rig.device).unwrap();
    encode_stats::take();
    record_schedule(
        schedule,
        &raster,
        &mut encoder,
        completed,
        None,
        |_, _, _, _| Ok(()),
    )
    .unwrap();
    encoder.finish().cancel();
    counts()
}

#[test]
fn passes_that_load_the_target_of_the_pass_before_are_joinable() {
    let (mut rig, queue) = rig();
    let operations = rig.chain(3, 1);
    let packet = rig
        .registry
        .compile_operations(&rig.device, operations)
        .unwrap();
    let entries = programs(&packet);
    assert_eq!(
        record_entries((&rig, &queue), &packet, &entries, &[], &[]),
        (2, 0)
    );
}

#[test]
fn work_between_two_passes_splits_only_the_next_one() {
    let (mut rig, queue) = rig();
    let mut operations = rig.chain(3, 1);
    let compute = packet(&rig.device, &rig.registry, 1).operations()[0].clone();
    operations.insert(1, compute);
    let packet = rig
        .registry
        .compile_operations(&rig.device, operations)
        .unwrap();
    let entries = programs(&packet);
    assert_eq!(
        record_entries((&rig, &queue), &packet, &entries, &[], &[]),
        (1, 1)
    );
}

#[test]
fn a_feature_between_two_passes_hides_the_earlier_one() {
    let (mut rig, queue) = rig();
    let (pass, view) = feature(&rig.device, "between", 0);
    let operations = rig.chain(3, 1);
    let packet = rig
        .registry
        .compile_operations(&rig.device, operations)
        .unwrap();
    let mut entries = programs(&packet);
    entries.insert(1, AuthoredEntry::Feature(&pass));
    let views = [view];
    for completed in [&[][..], &[pass.entry()][..]] {
        assert_eq!(
            record_entries((&rig, &queue), &packet, &entries, &views, completed),
            (1, 0),
            "only the last two passes are neighbours, completed: {completed:?}"
        );
    }
}

/// A pass that loads and stores the target of the rig.
fn loaded(rig: &Rig) -> RasterPass {
    let mut pass = rig.pass("joined");
    let color = pass.colors[0].as_mut().unwrap();
    color.before = Some(1);
    color.load = AttachmentLoad::Load;
    pass
}

fn with_color(rig: &Rig, view: &CheckedView) -> RasterPass {
    let mut pass = loaded(rig);
    pass.colors[0].as_mut().unwrap().view = view.clone();
    pass
}

fn with_depth(rig: &Rig, view: &CheckedView, read_only: bool) -> RasterPass {
    let mut pass = loaded(rig);
    pass.depth = Some(DepthAttachment {
        view: view.clone(),
        before: Some(1),
        load: AttachmentLoad::Load,
        store: wgpu::StoreOp::Store,
        read_only,
    });
    pass
}

fn draws(pass: RasterPass) -> TypedOperation {
    TypedOperation::new(
        pass.id,
        TypedWork::Draws {
            pass,
            draws: Vec::new().into(),
        },
    )
}

/// The counts of two operations recorded one after the other. Nothing validates them, so a case
/// needs only the parts the count reads.
fn pair(earlier: &TypedOperation, later: &TypedOperation) -> Counts {
    encode_stats::take();
    let mut joins = PassJoins::default();
    joins.record(earlier);
    joins.record(later);
    counts()
}

/// Views of both mips of the first layer and of the second layer of one new texture.
fn views(rig: &mut Rig, format: wgpu::TextureFormat) -> [CheckedView; 3] {
    let texture = rig.device.create_texture(&wgpu::TextureDescriptor {
        label: Some("joined attachments"),
        size: wgpu::Extent3d {
            width: 4,
            height: 4,
            depth_or_array_layers: 2,
        },
        mip_level_count: 2,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
        view_formats: &[],
    });
    let key = rig
        .registry
        .import(
            &texture,
            ResourceLifetime::FrameLocal,
            Semantic::Unspecified,
            None,
            &[],
        )
        .unwrap();
    [(0, 0), (1, 0), (0, 1)].map(|(mip, layer)| {
        let range = TextureRange::single(mip, layer, wgpu::TextureAspect::All);
        rig.registry.view(key, range, 1).unwrap()
    })
}

#[test]
fn only_a_pass_that_loads_the_same_stored_colors_is_joinable() {
    let (mut rig, _) = rig();
    let [base, mip, layer] = views(&mut rig, FORMAT);
    let first = draws(with_color(&rig, &base));
    assert_eq!(pair(&first, &first), (1, 0), "same target");

    let mut cleared = with_color(&rig, &base);
    cleared.colors[0].as_mut().unwrap().load = AttachmentLoad::ClearColor(wgpu::Color::BLACK);
    let mut extra = with_color(&rig, &base);
    extra.colors.push(None);
    for (name, later) in [
        ("other texture", loaded(&rig)),
        ("other mip", with_color(&rig, &mip)),
        ("other layer", with_color(&rig, &layer)),
        ("cleared", cleared),
        ("another color slot", extra),
    ] {
        assert_eq!(pair(&first, &draws(later)), (0, 0), "{name}");
    }

    let mut discarded = with_color(&rig, &base);
    discarded.colors[0].as_mut().unwrap().store = wgpu::StoreOp::Discard;
    assert_eq!(pair(&draws(discarded), &first), (0, 0), "discarded");
}

#[test]
fn a_resolve_ends_a_pass_and_may_not_target_what_the_earlier_pass_samples() {
    let (mut rig, _) = rig();
    let [base, target, _] = views(&mut rig, FORMAT);
    let plain = with_color(&rig, &base);
    let mut resolving = plain.clone();
    resolving.colors[0].as_mut().unwrap().resolve = Some(target.clone());
    let (plain_draws, resolving) = (draws(plain.clone()), draws(resolving));
    assert_eq!(pair(&plain_draws, &resolving), (1, 0), "later resolves");
    assert_eq!(pair(&resolving, &plain_draws), (0, 0), "earlier resolves");

    let mut sampling = plain;
    sampling.uses = vec![ResourceUse::read(target, UseKind::Sampled)].into();
    assert_eq!(
        pair(&draws(sampling), &resolving),
        (0, 0),
        "resolves into a sampled texture"
    );
}

#[test]
fn depth_attachments_must_agree() {
    let (mut rig, _) = rig();
    let [base, mip, _] = views(&mut rig, wgpu::TextureFormat::Depth32Float);
    let first = draws(with_depth(&rig, &base, false));
    assert_eq!(pair(&first, &first), (1, 0), "same depth");

    let mut cleared = with_depth(&rig, &base, false);
    cleared.depth.as_mut().unwrap().load = AttachmentLoad::ClearDepth(1.0);
    for (name, later) in [
        ("no depth", loaded(&rig)),
        ("other mip", with_depth(&rig, &mip, false)),
        ("read only", with_depth(&rig, &base, true)),
        ("cleared", cleared),
    ] {
        assert_eq!(pair(&first, &draws(later)), (0, 0), "{name}");
    }

    let mut discarded = with_depth(&rig, &base, false);
    discarded.depth.as_mut().unwrap().store = wgpu::StoreOp::Discard;
    assert_eq!(pair(&draws(discarded), &first), (0, 0), "discarded");
}

#[test]
fn a_pass_that_writes_storage_is_not_joinable_either_way() {
    let (mut rig, _) = rig();
    let [texture, ..] = views(&mut rig, FORMAT);
    let buffer = rig.vertices(&[[0.0; 2]]);
    let plain = draws(loaded(&rig));

    let mut reads = plain.clone();
    reads.buffers = vec![BufferUse::read(buffer.clone(), BufferUseKind::Storage)].into();
    assert_eq!(pair(&reads, &plain), (1, 0), "storage read");

    let mut writes_buffer = plain.clone();
    writes_buffer.buffers = vec![BufferUse::read_write(buffer, 0, BufferUseKind::Storage)].into();
    let mut pass = loaded(&rig);
    pass.uses = vec![ResourceUse {
        view: texture,
        before: None,
        access: AccessMode::Write,
        kind: UseKind::Storage,
        store: true,
    }]
    .into();
    for (name, writes) in [("buffer", writes_buffer), ("texture", draws(pass))] {
        assert_eq!(pair(&writes, &plain), (0, 0), "{name} written earlier");
        assert_eq!(pair(&plain, &writes), (0, 0), "{name} written later");
    }
}
