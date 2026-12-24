use super::*;
use crate::compositor::pass_plan::{OpaqueRouting, PassPlanMut};
use crate::water::{planning, snapshots};

/// An opaque pass that writes a colour and a depth of the given names, whose views join `views`.
fn opaque_pass(
    device: &wgpu::Device,
    config: FrameConfig,
    views: &mut Vec<AttachmentView>,
    occurrence: u32,
    names: [&'static str; 2],
) -> PassDeclaration {
    let view = |name, format| {
        let texture = crate::ssao::passes::texture(device, config.size, format);
        AttachmentView::new(ResourceRef::new(name), &texture).unwrap()
    };
    let color = view(names[0], config.format);
    let depth = view(names[1], wgpu::TextureFormat::Depth32Float);
    let mut pass = PassDeclaration::nth(PassSlot::Opaque, occurrence);
    pass.color = Some(crate::compositor::attachment(
        color.resource(),
        &color,
        false,
    ));
    pass.depth = Some(crate::compositor::attachment(
        depth.resource(),
        &depth,
        true,
    ));
    views.extend([color, depth]);
    pass
}

/// The snapshot passes of a frame whose game reads the colour and the post-water depth.
fn snapshot_declaration(
    device: &wgpu::Device,
    (config, uniform): (FrameConfig, &FrameUniform),
    plan: PassPlanMut<'_>,
    opaque: &OpaqueRouting<'_>,
    before_alpha: bool,
) -> worldrunner_render_post::FeatureDeclaration {
    planning::snapshot_feature(
        device,
        &mut None,
        planning::SnapshotFrame {
            config,
            uniform,
            slot: 0,
        },
        plan,
        opaque,
        planning::snapshot_request(&[
            ResourceRef::new(snapshots::COLOR),
            ResourceRef::new(snapshots::POST_WATER_DEPTH),
        ])
        .union(planning::stock_snapshot_request(true, false, before_alpha)),
    )
    .unwrap()
    .drawing
    .unwrap()
    .declaration
}

#[test]
fn stock_alpha_reflections_use_stock_attachments_with_auxiliary_opaque_first() {
    let (device, _queue) = wgpu::Device::noop(&wgpu::DeviceDescriptor::default());
    let config = FrameConfig::new([8, 8], wgpu::TextureFormat::Rgba16Float, 1);
    let mut screen = SceneMetadata::new(&device, config.size, neutral_ao()).unwrap();
    let ssr = Ssr::new(&device, config, settings(), &mut screen).unwrap();
    let frame = frame();
    let mut views = Vec::new();
    let aux = ["auxiliary color", "auxiliary depth"];
    let stock = ["stock color", "stock depth"];
    let passes = vec![
        opaque_pass(&device, config, &mut views, 1, aux),
        opaque_pass(&device, config, &mut views, 0, stock),
    ];
    for before_alpha in [false, true] {
        let mut passes = passes.clone();
        let mut views = views.clone();
        if before_alpha {
            let mut alpha = passes[1].clone();
            alpha.slot = PassSlot::TransparentAlpha;
            alpha.occurrence = PassEntry::STOCK_MESH_ALPHA.occurrence();
            passes.push(alpha);
        }
        let authored = passes.clone();
        let opaque = OpaqueRouting::new(&authored, None);
        let source = opaque.select().unwrap();
        let reflection = ssr.feature(&frame, &views, config, None, source).unwrap();
        reflection
            .schedule(&mut passes, &mut views, source.pass.entry())
            .unwrap();
        assert_receiver_producer(&passes, stock[0]);
        let snapshot = snapshot_declaration(
            &device,
            (config, &frame),
            PassPlanMut::new(&mut passes, &mut views),
            &opaque,
            before_alpha,
        );
        assert_stock_sources(
            &passes,
            &snapshot,
            reflection.resolve_slot(),
            stock,
            before_alpha,
        );
    }
}

/// The reflection resolve writes the stock colour, and the snapshots copy the stock attachments.
fn assert_stock_sources(
    passes: &[PassDeclaration],
    snapshot: &worldrunner_render_post::FeatureDeclaration,
    resolve_slot: PassSlot,
    stock: [&'static str; 2],
    before_alpha: bool,
) {
    let resolve = passes
        .iter()
        .find(|pass| pass.slot == resolve_slot)
        .unwrap();
    let source = |slot| {
        snapshot
            .passes
            .iter()
            .find(|pass| pass.slot == slot)
            .unwrap()
            .reads[0]
    };
    let depth_slot = if before_alpha {
        PassSlot::BeforeAlphaDepth
    } else {
        PassSlot::AfterWaterDepth
    };
    assert_eq!(
        [
            resolve.color.as_ref().unwrap().resource,
            source(PassSlot::AfterOpaqueSnapshot),
            source(depth_slot)
        ],
        [stock[0], stock[0], stock[1]].map(ResourceRef::new),
        "before_alpha={before_alpha}",
    );
}

fn assert_receiver_producer(passes: &[PassDeclaration], expected: &'static str) {
    let products = forward::resources();
    let producers: Vec<_> = passes
        .iter()
        .filter(|pass| {
            pass.additional_colors
                .iter()
                .any(|color| products.contains(&color.resource))
        })
        .collect();
    assert_eq!(producers.len(), 1);
    assert_eq!(
        producers[0].color.as_ref().unwrap().resource,
        ResourceRef::new(expected)
    );
    assert_eq!(
        producers[0]
            .additional_colors
            .iter()
            .map(|color| color.resource)
            .collect::<Vec<_>>(),
        products,
    );
}
