//! Work and refusals of `PrepareContext::check_writes`, on a no-op device: these tests open no
//! GPU.
use super::VIEWS_EXAMINED;
use crate::{AttachmentView, FrameError, PrepareContext, PreparedWrite, ResourceRef};

fn texture(device: &wgpu::Device, label: &str) -> wgpu::Texture {
    device.create_texture(&wgpu::TextureDescriptor {
        label: Some(label),
        size: wgpu::Extent3d {
            width: 4,
            height: 4,
            depth_or_array_layers: 2,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::Rgba8Unorm,
        usage: wgpu::TextureUsages::COPY_DST | wgpu::TextureUsages::TEXTURE_BINDING,
        view_formats: &[],
    })
}

const fn layer(name: &'static str, layer: u32) -> ResourceRef {
    ResourceRef {
        name,
        version: 0,
        mip: 0,
        layer,
    }
}

const NAMES: [&str; 32] = [
    "v00", "v01", "v02", "v03", "v04", "v05", "v06", "v07", "v08", "v09", "v10", "v11", "v12",
    "v13", "v14", "v15", "v16", "v17", "v18", "v19", "v20", "v21", "v22", "v23", "v24", "v25",
    "v26", "v27", "v28", "v29", "v30", "v31",
];

/// Runs `check` in an open preparation of a no-op device whose frame shows `views` of
/// `textures`, each view `(texture index, resource)`.
fn with_views(
    views: &[(usize, ResourceRef)],
    check: impl FnOnce(&PrepareContext<'_>, &[wgpu::Texture]),
) {
    let (device, queue) = wgpu::Device::noop(&wgpu::DeviceDescriptor::default());
    let authority = crate::test_authority(&queue);
    let count = views.iter().map(|&(index, _)| index + 1).max().unwrap_or(0);
    let textures: Vec<_> = (0..count).map(|_| texture(&device, "view")).collect();
    let views: Vec<_> = views
        .iter()
        .map(|&(index, resource)| {
            AttachmentView::new(resource, &textures[index])
                .unwrap()
                .with_prepared_contents()
        })
        .collect();
    let prepared = authority
        .prepare(&device, |encoder, _| {
            let mut context = PrepareContext::new(&device, encoder)?;
            context.set_views(&views);
            context.open_preparation();
            check(&context, &textures);
            Ok::<_, FrameError>(())
        })
        .unwrap();
    prepared.cancel();
}

#[test]
fn a_write_compares_only_the_views_of_the_texture_it_writes() {
    let views: Vec<_> = NAMES
        .iter()
        .enumerate()
        .map(|(index, &name)| (index, layer(name, 0)))
        .collect();
    with_views(&views, |context, textures| {
        VIEWS_EXAMINED.set(0);
        for _ in 0..4 {
            let writes = [PreparedWrite::layer(&textures[7], 0, 0)];
            context
                .check_writes("transfer", &[layer("v07", 0)], &writes)
                .unwrap();
        }
        assert_eq!(
            VIEWS_EXAMINED.get(),
            4,
            "one view per write, not every view"
        );
    });
}

#[test]
fn a_write_of_another_view_than_declared_is_still_refused() {
    let views = [(0, layer("blocks", 0)), (0, layer("blocks", 1))];
    with_views(&views, |context, textures| {
        let writes = [PreparedWrite::layer(&textures[0], 0, 1)];
        for _ in 0..2 {
            assert_eq!(
                context.check_writes("transfer", &[layer("blocks", 0)], &writes),
                Err(FrameError::PreparedWriteMismatch {
                    label: "transfer",
                    declared: vec![layer("blocks", 0)],
                    written: vec![layer("blocks", 1)],
                }),
                "an identical bad write is refused every time"
            );
        }
    });
}

#[test]
fn a_frame_with_other_views_names_writes_by_its_own_views() {
    // Frame one shows only layer 0; a write of layer 1 is named after it.
    with_views(&[(0, layer("blocks", 0))], |context, textures| {
        let writes = [PreparedWrite::layer(&textures[0], 0, 1)];
        assert_eq!(
            context.check_writes("transfer", &[layer("blocks", 1)], &writes),
            Ok(())
        );
    });
    // Frame two shows the texture under another name: the same write is named by it.
    with_views(&[(0, layer("cascades", 0))], |context, textures| {
        let writes = [PreparedWrite::layer(&textures[0], 0, 1)];
        assert_eq!(
            context.check_writes("transfer", &[layer("blocks", 1)], &writes),
            Err(FrameError::PreparedWriteMismatch {
                label: "transfer",
                declared: vec![layer("blocks", 1)],
                written: vec![layer("cascades", 1)],
            })
        );
    });
}

#[test]
fn a_write_of_a_texture_the_frame_does_not_show_is_the_owners_own() {
    with_views(
        &[(0, layer("blocks", 0)), (1, layer("other", 0))],
        |context, textures| {
            let (device, _) = wgpu::Device::noop(&wgpu::DeviceDescriptor::default());
            let owned = texture(&device, "owned");
            let writes = [
                PreparedWrite::layer(&owned, 0, 0),
                PreparedWrite::layer(&textures[0], 0, 0),
            ];
            assert_eq!(
                context.check_writes("transfer", &[layer("blocks", 0)], &writes),
                Ok(())
            );
        },
    );
}
