//! What a render pass is told when consecutive draws set the same state. Every test records its
//! scene twice on a fresh rig, once skipping the sets the pass already holds and once recording
//! full state on every draw, and requires the same pixels from both.
use super::*;
use crate::AttachmentLoad;
use crate::contracts::encode_stats::{self, SetStats};
use crate::contracts::{
    BufferUse, BufferUseKind, BufferView, CheckedDraw, DepthAttachment, DrawGeometry, IndexBinding,
    ResourceLifetime, Semantic, TextureRange,
};
use crate::operations_draw_test_support::{BLUE, GREEN, RED, Rig, geometry, pixel, quad, reads};

type Image = Vec<u8>;

/// Records the operations `scene` builds with skipping and with full state, each on a rig of its
/// own, and returns both images and the set counts of each. `rounds` encodes of each recording
/// are made: the first encode records draws one by one and later ones replay bundles.
fn both(
    rounds: usize,
    scene: impl Fn(&mut Rig) -> Vec<TypedOperation>,
) -> ((Image, SetStats), (Image, SetStats)) {
    let record = |full| {
        encode_stats::record_full_state(full);
        let mut rig = Rig::new();
        let operations = scene(&mut rig);
        let mut image = Vec::new();
        encode_stats::take_sets();
        for _ in 0..rounds {
            encode_stats::take_sets();
            image = rig.run(operations.clone());
        }
        let sets = encode_stats::take_sets();
        encode_stats::record_full_state(false);
        (image, sets)
    };
    let skipping = record(false);
    let full = record(true);
    assert_eq!(full.1.skipped, 0, "the reference records everything");
    assert_eq!(
        skipping.0, full.0,
        "skipping sets draws the pixels full state does"
    );
    (skipping, full)
}

/// Two quads in one buffer: the left half of the target, then the right half.
fn two_quads(rig: &mut Rig) -> (BufferView, BufferView, BufferView) {
    let points: Vec<[f32; 2]> = quad([-1.0, 0.0])
        .into_iter()
        .chain(quad([0.0, 1.0]))
        .collect();
    let all = rig.vertices(&points);
    let key = all.allocation();
    let left = rig.registry.buffer_view(key, 0..48, 0).unwrap();
    let right = rig.registry.buffer_view(key, 48..96, 0).unwrap();
    (all, left, right)
}

fn list(rig: &Rig, buffers: Vec<BufferUse>, draws: Vec<CheckedDraw>) -> TypedOperation {
    let pass = rig.pass("pass state");
    let mut operation = TypedOperation::new(
        pass.id,
        TypedWork::Draws {
            pass,
            draws: draws.into(),
        },
    );
    operation.buffers = buffers.into();
    operation
}

fn indexed(
    stream: &BufferView,
    index: &BufferView,
    elements: std::ops::Range<u32>,
) -> DrawGeometry {
    DrawGeometry {
        vertex_buffers: vec![stream.clone()],
        index: Some(IndexBinding {
            view: index.clone(),
            format: wgpu::IndexFormat::Uint16,
        }),
        elements,
        base_vertex: 0,
        instances: 0..1,
        indirect: None,
    }
}

#[test]
fn draws_that_share_state_set_it_once() {
    let (skipping, full) = both(1, |rig| {
        let (all, ..) = two_quads(rig);
        let indices: Vec<u8> = (0u16..12).flat_map(u16::to_le_bytes).collect();
        let buffer = wgpu::util::DeviceExt::create_buffer_init(
            &rig.device,
            &wgpu::util::BufferInitDescriptor {
                label: Some("indices"),
                contents: &indices,
                usage: wgpu::BufferUsages::INDEX,
            },
        );
        let index = rig.import(&buffer);
        let group = rig.fill([1.0, 0.0, 0.0, 1.0], wgpu::ShaderStages::FRAGMENT);
        // Other element ranges of the same pipeline, group, stream and indices.
        let first = rig
            .draw(
                "fs",
                vec![group.bindings.clone()],
                indexed(&all, &index, 0..6),
            )
            .unwrap();
        let draws: Vec<_> = [0..6, 6..12, 0..6]
            .into_iter()
            .map(|elements| {
                first
                    .rebind(
                        vec![group.bindings.clone()],
                        indexed(&all, &index, elements),
                    )
                    .unwrap()
            })
            .collect();
        let mut uses = reads(&[&group.view], &[&all]);
        uses.push(BufferUse::read(index, BufferUseKind::Index));
        vec![list(rig, uses, draws)]
    });
    assert_eq!(
        skipping.1,
        SetStats {
            recorded: 4,
            skipped: 8
        },
        "one pipeline, group, stream and index buffer for three draws"
    );
    assert_eq!(full.1.recorded, 12);
    assert_eq!(pixel(&skipping.0, 0, 0), RED);
    assert_eq!(pixel(&skipping.0, 3, 3), RED);
}

#[test]
fn draws_that_change_state_set_what_changed() {
    let (skipping, _) = both(1, |rig| {
        let (all, left, right) = two_quads(rig);
        let red = rig.fill([1.0, 0.0, 0.0, 1.0], wgpu::ShaderStages::FRAGMENT);
        let plain = |view: &BufferView| {
            rig.draw("fs_plain", Vec::new(), geometry(view.clone()))
                .unwrap()
        };
        let filled = |view: &BufferView| {
            rig.draw("fs", vec![red.bindings.clone()], geometry(view.clone()))
                .unwrap()
        };
        // Another pipeline and stream range on each draw. The group is set once and held while
        // the pipeline without groups runs between.
        let draws = vec![plain(&left), filled(&right), plain(&left), filled(&right)];
        vec![list(rig, reads(&[&red.view], &[&all]), draws)]
    });
    assert_eq!(
        skipping.1,
        SetStats {
            recorded: 9,
            skipped: 1
        },
        "four pipelines, four stream ranges and the group once"
    );
    assert_eq!(pixel(&skipping.0, 0, 0), GREEN);
    assert_eq!(pixel(&skipping.0, 3, 0), RED);

    // The same pipeline over another range of the stream sets only the stream.
    let (skipping, _) = both(1, |rig| {
        let (all, left, right) = two_quads(rig);
        let base = rig
            .draw("fs_plain", Vec::new(), geometry(left.clone()))
            .unwrap();
        let plain = |view: &BufferView| base.rebind(Vec::new(), geometry(view.clone())).unwrap();
        let draws = vec![plain(&left), plain(&right), plain(&left)];
        vec![list(rig, reads(&[], &[&all]), draws)]
    });
    assert_eq!(
        skipping.1,
        SetStats {
            recorded: 4,
            skipped: 2
        }
    );
}

#[test]
fn a_new_pass_sets_everything_again() {
    let (skipping, full) = both(1, |rig| rig.chain(2, 3));
    assert_eq!(
        skipping.1,
        SetStats {
            recorded: 4,
            skipped: 8
        },
        "each of two passes sets its pipeline and stream once for three draws"
    );
    assert_eq!(full.1.recorded, 12);
    assert_eq!(pixel(&skipping.0, 1, 1), GREEN);
}

fn depth_stencil_view(rig: &mut Rig) -> crate::contracts::CheckedView {
    let texture = rig.device.create_texture(&wgpu::TextureDescriptor {
        label: Some("pass state depth"),
        size: wgpu::Extent3d {
            width: 4,
            height: 4,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::Depth24PlusStencil8,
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
    rig.registry
        .view(key, TextureRange::single(0, 0, wgpu::TextureAspect::All), 1)
        .unwrap()
}

fn stencil_bundle_operations(rig: &mut Rig) -> Vec<TypedOperation> {
    let (all, left, right) = two_quads(rig);
    let blue = rig.fill([0.0, 0.0, 1.0, 1.0], wgpu::ShaderStages::FRAGMENT);
    let red = rig.fill([1.0, 0.0, 0.0, 1.0], wgpu::ShaderStages::FRAGMENT);
    let depth_view = depth_stencil_view(rig);
    let state = |stencil: wgpu::StencilState| wgpu::DepthStencilState {
        format: wgpu::TextureFormat::Depth24PlusStencil8,
        depth_write_enabled: Some(false),
        depth_compare: Some(wgpu::CompareFunction::Always),
        stencil,
        bias: wgpu::DepthBiasState::default(),
    };
    // Passes where the reference differs from the cleared 0, so a reference lost with the
    // bundle would draw nothing.
    let face = wgpu::StencilFaceState {
        compare: wgpu::CompareFunction::NotEqual,
        ..wgpu::StencilFaceState::IGNORE
    };
    let draw = |stencil: wgpu::StencilState,
                group: &crate::operations_draw_test_support::Group,
                view: &BufferView| {
        let mut descriptor = rig.pipeline("fs", None);
        descriptor.depth_stencil = Some(state(stencil));
        CheckedDraw::with_geometry(
            &rig.device,
            &descriptor,
            vec![group.bindings.clone()],
            geometry(view.clone()),
        )
        .unwrap()
    };
    let tested = wgpu::StencilState {
        front: face,
        back: face,
        read_mask: 0xff,
        write_mask: 0,
    };
    let stenciled = draw(tested, &blue, &left).with_stencil_reference(1);
    let bundled = draw(wgpu::StencilState::default(), &red, &right);
    let mut pass = rig.pass("pass state bundle");
    pass.depth = Some(DepthAttachment {
        view: depth_view,
        before: None,
        load: AttachmentLoad::ClearDepth(1.0),
        store: wgpu::StoreOp::Store,
        read_only: false,
    });
    let draws = vec![stenciled.clone(), bundled.clone(), bundled, stenciled];
    let mut operation = TypedOperation::new(
        pass.id,
        TypedWork::Draws {
            pass,
            draws: draws.into(),
        },
    );
    operation.buffers = reads(&[&blue.view, &red.view], &[&all]).into();
    vec![operation]
}

#[test]
fn a_direct_draw_after_a_bundle_sets_what_the_bundle_cleared() {
    // Encoded twice, so the second encode replays: the stencil draws are recorded directly and
    // the draws between them run in a bundle, which clears the pipeline, groups and buffers.
    let (skipping, full) = both(2, stencil_bundle_operations);
    assert_eq!(pixel(&skipping.0, 0, 0), BLUE);
    assert_eq!(pixel(&skipping.0, 3, 0), RED);
    // The last encode replays. The first stencil draw sets its pipeline, reference, group and
    // stream; the bundle clears all but the reference; the last draw sets the pipeline, group and
    // stream again and skips the reference.
    assert_eq!(
        skipping.1,
        SetStats {
            recorded: 7,
            skipped: 1
        }
    );
    assert_eq!(full.1.recorded, 8);
}
