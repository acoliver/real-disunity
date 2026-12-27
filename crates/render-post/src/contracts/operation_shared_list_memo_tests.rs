use super::operation_admit_memo_tests::{admit, noop_rig};
use super::*;
use crate::contracts::{AttachmentLoad, DepthAttachment, ResourceLifetime, Semantic, TextureRange};

fn changed_operation(
    mutate: impl FnOnce(&mut crate::operations_draw_test_support::Rig, &mut TypedOperation),
) {
    let mut rig = noop_rig();
    let mut operations = rig.chain(2, 2);
    for _ in 0..2 {
        let (result, _) = admit(&rig, operations.clone());
        result.unwrap();
    }
    mutate(&mut rig, &mut operations[0]);
    let (result, stats) = admit(&rig, operations);
    result.unwrap();
    assert_eq!(stats.operations_validated, 1);
    assert_eq!(stats.operations_reused, 1);
}

fn draw_list(operation: &mut TypedOperation) -> &mut Vec<crate::contracts::CheckedDraw> {
    let TypedWork::Draws { draws, .. } = &mut operation.work else {
        unreachable!();
    };
    std::sync::Arc::make_mut(draws)
}

fn draw_pass(operation: &mut TypedOperation) -> &mut RasterPass {
    let TypedWork::Draws { pass, .. } = &mut operation.work else {
        unreachable!();
    };
    pass
}

#[test]
fn changed_use_misses_the_operation_memo() {
    changed_operation(|rig, operation| {
        let use_ = &operation.buffers[0];
        let changed = rig
            .registry
            .buffer_view(
                use_.view.allocation(),
                use_.view.range().clone(),
                use_.view.version() + 1,
            )
            .unwrap();
        let mut use_ = use_.clone();
        use_.view = changed;
        std::sync::Arc::make_mut(&mut operation.buffers).push(use_);
    });
}

#[test]
fn changed_draw_misses_the_operation_memo() {
    changed_operation(|_, operation| {
        draw_list(operation).pop();
    });
}

#[test]
fn changed_color_misses_the_operation_memo() {
    changed_operation(|_, operation| {
        draw_pass(operation).colors[0].as_mut().unwrap().load =
            AttachmentLoad::ClearColor(wgpu::Color::WHITE);
    });
}

#[test]
fn changed_depth_misses_the_operation_memo() {
    changed_operation(|rig, operation| {
        let texture = rig.device.create_texture(&wgpu::TextureDescriptor {
            label: Some("memo depth"),
            size: wgpu::Extent3d {
                width: 4,
                height: 4,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Depth32Float,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
            view_formats: &[],
        });
        let key = rig
            .registry
            .import(
                &texture,
                ResourceLifetime::ImportedReadOnly,
                Semantic::Unspecified,
                None,
                &[],
            )
            .unwrap();
        let view = rig
            .registry
            .view(
                key,
                TextureRange::single(0, 0, wgpu::TextureAspect::DepthOnly),
                1,
            )
            .unwrap();
        draw_pass(operation).depth = Some(DepthAttachment {
            view,
            before: None,
            load: AttachmentLoad::ClearDepth(1.0),
            store: wgpu::StoreOp::Store,
            read_only: false,
        });
    });
}
