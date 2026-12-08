use super::*;
use crate::compositor::pass_plan::PassPlanMut;
use crate::water::{planning, snapshots};

#[test]
fn stock_alpha_reflections_use_stock_attachments_with_auxiliary_opaque_first() {
    let (device, _queue) = wgpu::Device::noop(&wgpu::DeviceDescriptor::default());
    let config = FrameConfig::new([8, 8], wgpu::TextureFormat::Rgba16Float, 1);
    let mut screen = SceneMetadata::new(&device, config.size, neutral_ao()).unwrap();
    let ssr = Ssr::new(&device, config, settings(), &mut screen).unwrap();
    let frame = frame();
    let mut views = Vec::new();
    let mut opaque = |occurrence, names: [&'static str; 2]| {
        let view = |name, format| {
            let texture = crate::ssao::passes::texture(&device, config.size, format);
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
    };
    let aux = ["auxiliary color", "auxiliary depth"];
    let stock = ["stock color", "stock depth"];
    let passes = vec![opaque(1, aux), opaque(0, stock)];
    for (before_alpha, names) in [(false, aux), (true, stock)] {
        let mut passes = passes.clone();
        let mut views = views.clone();
        if before_alpha {
            let mut alpha = passes[1].clone();
            alpha.slot = PassSlot::TransparentAlpha;
            alpha.occurrence = PassEntry::STOCK_MESH_ALPHA.occurrence();
            passes.push(alpha);
        }
        let plan = PassPlan {
            passes: &passes,
            views: &views,
        };
        let reflection = ssr
            .feature(&frame, plan, config, None, before_alpha)
            .unwrap();
        reflection.schedule(&mut passes, &mut views).unwrap();
        let snapshot = planning::snapshot_feature(
            &device,
            &mut None,
            planning::SnapshotFrame {
                config,
                uniform: &frame,
                slot: 0,
                raw: true,
            },
            PassPlanMut::new(&mut passes, &mut views),
            &[
                ResourceRef::new(snapshots::COLOR),
                ResourceRef::new(snapshots::POST_WATER_DEPTH),
            ],
            false,
            before_alpha,
        )
        .unwrap()
        .drawing
        .unwrap()
        .declaration;
        let resolve = passes
            .iter()
            .find(|pass| pass.slot == reflection.resolve_slot())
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
            [names[0], names[0], names[1]].map(ResourceRef::new),
            "before_alpha={before_alpha}",
        );
    }
}
