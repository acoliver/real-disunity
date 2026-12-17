use super::*;
use worldrunner_render_post::{AttachmentDeclaration, AttachmentLoad, ResourceRef};

fn opaque_pass(
    occurrence: u32,
    color_name: &'static str,
    depth_name: &'static str,
) -> PassDeclaration {
    let mut pass = PassDeclaration::nth(PassSlot::Opaque, occurrence);
    pass.color = Some(AttachmentDeclaration {
        resource: ResourceRef::new(color_name),
        format: wgpu::TextureFormat::Rgba16Float,
        size: [8, 8],
        samples: 1,
        load: AttachmentLoad::ClearColor(wgpu::Color::BLACK),
        store: wgpu::StoreOp::Store,
        read_only: false,
    });
    pass.depth = Some(AttachmentDeclaration {
        resource: ResourceRef::new(depth_name),
        format: wgpu::TextureFormat::Depth32Float,
        size: [8, 8],
        samples: 1,
        load: AttachmentLoad::ClearDepth(1.0),
        store: wgpu::StoreOp::Store,
        read_only: false,
    });
    pass
}

fn stock_alpha(stock: &PassDeclaration) -> PassDeclaration {
    let mut alpha = stock.clone();
    alpha.slot = PassSlot::TransparentAlpha;
    alpha.occurrence = PassEntry::STOCK_MESH_ALPHA.occurrence();
    alpha.color.as_mut().unwrap().load = AttachmentLoad::Load;
    let depth = alpha.depth.as_mut().unwrap();
    depth.load = AttachmentLoad::Load;
    depth.read_only = true;
    alpha
}

#[test]
fn auxiliary_first_keeps_both_stock_targets_with_caller_transparency() {
    let passes = [
        opaque_pass(1, "auxiliary color", "auxiliary depth"),
        PassDeclaration::nth(PassSlot::TransparentAlpha, 5),
        opaque_pass(0, "stock color", "stock depth"),
    ];
    for hint in [None, Some(false)] {
        let routing = OpaqueRouting::new(&passes, hint);
        let scans = &crate::blend_work_tests::PASS_SCANS;
        let before = scans.with(std::cell::Cell::get);
        for _ in 0..2 {
            let source = routing.select().unwrap();
            assert!(!source.mesh_alpha);
            assert_eq!(source.pass.entry(), PassEntry::new(PassSlot::Opaque));
            assert_eq!(source.pass.color, passes[2].color);
            assert_eq!(source.pass.depth, passes[2].depth);
        }
        assert_eq!(
            scans.with(std::cell::Cell::get) - before,
            usize::from(hint.is_none())
        );
    }
}

#[test]
fn a_single_custom_opaque_is_unambiguous_but_multiple_need_the_stock_entry() {
    let passes = [opaque_pass(1, "a", "z"), opaque_pass(2, "b", "w")];
    for hint in [None, Some(false)] {
        let single = OpaqueRouting::new(&passes[..1], hint).select().unwrap();
        assert_eq!(single.pass.entry(), passes[0].entry());
        for ambiguous in [&passes[..], &passes[..0]] {
            assert!(matches!(OpaqueRouting::new(ambiguous, hint).select(),
                Err(FrameError::MissingPass(entry)) if entry == PassEntry::new(PassSlot::Opaque)));
        }
    }
}

#[test]
fn stock_mesh_alpha_requires_the_stock_pair() {
    let stock = opaque_pass(0, "stock color", "stock depth");
    let mut passes = [opaque_pass(1, "aux", "depth"), stock_alpha(&stock), stock];
    assert!(matches!(
        OpaqueRouting::new(&passes[..1], Some(true)).select(),
        Err(FrameError::MissingPass(PassEntry::STOCK_MESH_ALPHA))
    ));
    for hint in [None, Some(true)] {
        let source = OpaqueRouting::new(&passes, hint).select().unwrap();
        assert!(source.mesh_alpha);
        assert_eq!(source.pass.entry(), passes[2].entry());
        assert!(matches!(OpaqueRouting::new(&passes[..2], hint).select(),
            Err(FrameError::MissingPass(entry)) if entry == passes[2].entry()));
    }
    for color in [true, false] {
        passes[1] = stock_alpha(&passes[2]);
        let alpha = &mut passes[1];
        let target = if color {
            &mut alpha.color
        } else {
            &mut alpha.depth
        };
        target.as_mut().unwrap().resource = ResourceRef::new("wrong target");
        assert!(matches!(OpaqueRouting::new(&passes, None).select(),
            Err(FrameError::AttachmentContract(entry)) if entry == passes[2].entry()));
    }
}
