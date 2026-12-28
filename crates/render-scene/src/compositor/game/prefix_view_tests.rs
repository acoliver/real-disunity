//! Depth-prefix planning can precede the frame’s opaque pass.
use super::GamePlanView;
use crate::frame::metadata::FrameProduct;
use worldrunner_render_post::{
    AttachmentDeclaration, AttachmentLoad, PassDeclaration, PassSlot, ResourceRef,
};

fn attachment(resource: ResourceRef, format: wgpu::TextureFormat) -> AttachmentDeclaration {
    AttachmentDeclaration {
        resource,
        format,
        size: [8, 8],
        samples: 1,
        load: AttachmentLoad::Load,
        store: wgpu::StoreOp::Store,
        read_only: false,
    }
}

fn prefix() -> PassDeclaration {
    let mut pass = PassDeclaration::new(PassSlot::DepthNormalPrepass);
    let normals = FrameProduct::normals();
    pass.color = Some(attachment(normals.resource(), normals.format()));
    pass.depth = Some(attachment(
        ResourceRef::new("scene depth"),
        wgpu::TextureFormat::Depth32FloatStencil8,
    ));
    pass
}

fn opaque() -> PassDeclaration {
    let mut pass = PassDeclaration::new(PassSlot::Opaque);
    pass.color = Some(attachment(
        ResourceRef::new("scene color"),
        wgpu::TextureFormat::Rgba8Unorm,
    ));
    pass.depth = prefix().depth;
    pass
}

fn products(view: &GamePlanView<'_>) -> Vec<ResourceRef> {
    view.passes()
        .iter()
        .filter(|pass| pass.slot == PassSlot::DepthNormalPrepass)
        .flat_map(|pass| pass.color.iter().chain(&pass.additional_colors))
        .map(|attachment| attachment.resource)
        .collect()
}

#[test]
fn product_selection_survives_replanning_with_opaque() {
    let mut declarations = vec![prefix()];
    let material = FrameProduct::material();
    declarations[0]
        .additional_colors
        .push(attachment(material.resource(), material.format()));
    let before = GamePlanView {
        declarations: &declarations,
    };
    assert!(!before.prepass_writes_frame_depth(), "no Opaque yet");
    let chosen = products(&before);
    assert_eq!(
        chosen,
        [FrameProduct::normals().resource(), material.resource()]
    );
    declarations.push(opaque());
    let complete = GamePlanView {
        declarations: &declarations,
    };
    assert!(complete.prepass_writes_frame_depth());
    assert_eq!(products(&complete), chosen);
}

#[test]
fn a_private_normal_only_prepass_differs_from_no_prepass() {
    let mut declarations = vec![opaque()];
    let material = FrameProduct::material();
    declarations[0]
        .additional_colors
        .push(attachment(material.resource(), material.format()));
    let absent = GamePlanView {
        declarations: &declarations,
    };
    assert!(!absent.prepass_writes_frame_depth());
    assert!(products(&absent).is_empty());
    let mut private = prefix();
    let depth = FrameProduct::prepass_depth();
    private.depth = Some(attachment(depth.resource(), depth.format()));
    declarations.insert(0, private);
    let present = GamePlanView {
        declarations: &declarations,
    };
    assert!(!present.prepass_writes_frame_depth());
    assert_eq!(products(&present), [FrameProduct::normals().resource()]);
}

#[test]
fn an_auxiliary_opaque_does_not_decide_which_depth_is_shared() {
    let mut other = opaque();
    other.occurrence = 1;
    other.depth.as_mut().unwrap().resource = ResourceRef::new("auxiliary depth");
    let mut declarations = [prefix(), other, opaque()];
    assert!(
        GamePlanView {
            declarations: &declarations
        }
        .prepass_writes_frame_depth()
    );
    declarations[0].depth.as_mut().unwrap().read_only = true;
    assert!(
        !GamePlanView {
            declarations: &declarations
        }
        .prepass_writes_frame_depth()
    );
}
