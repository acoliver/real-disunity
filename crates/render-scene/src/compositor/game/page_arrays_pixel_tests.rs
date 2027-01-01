use super::page_arrays_rig::{inspect, request};
use super::test_rig::Rig;
use super::{PageArrays, PageArraysDescription, PageWrite};

const PIXEL: &str = "page pixel target";

fn target() -> super::TargetDeclaration {
    super::TargetDeclaration::new(
        PIXEL,
        wgpu::TextureFormat::Rgba8Unorm,
        super::TargetExtent::Fixed([4, 4]),
    )
    .layers(2)
    .persistent()
    .with_usage(wgpu::TextureUsages::COPY_SRC)
}

fn arrays() -> PageArrays<u32> {
    PageArrays::new(PageArraysDescription {
        page_slots: 2,
        page_targets: vec![PIXEL],
        source_layers: 0,
        source_targets: Vec::new(),
        requirement_targets: Vec::new(),
    })
}

fn plan_page(
    rig: &Rig,
    pages: &mut PageArrays<u32>,
    key: u32,
    owner: &mut worldrunner_render_gpu::submission::Publications,
) -> u32 {
    let plan = pages
        .begin(owner, |_settled| request(&[key]), &rig.targets)
        .unwrap();
    let layer = plan
        .pages()
        .iter()
        .find(|(page, _, _)| *page == key)
        .unwrap()
        .1;
    pages
        .record(
            owner.clone(),
            super::PageWork::Page(key),
            &[PageWrite {
                target: PIXEL,
                layer,
                mip: 0,
            }],
            &rig.targets,
        )
        .unwrap();
    rig.stage_write(
        owner,
        PageWrite {
            target: PIXEL,
            layer,
            mip: 0,
        },
    );
    layer
}

fn clear_layer(
    encoder: &mut wgpu::CommandEncoder,
    texture: &wgpu::Texture,
    layer: u32,
    colour: wgpu::Color,
) {
    let view = texture.create_view(&wgpu::TextureViewDescriptor {
        dimension: Some(wgpu::TextureViewDimension::D2),
        base_array_layer: layer,
        array_layer_count: Some(1),
        ..Default::default()
    });
    let pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
        label: Some("page pixel clear"),
        color_attachments: &[Some(wgpu::RenderPassColorAttachment {
            view: &view,
            depth_slice: None,
            resolve_target: None,
            ops: wgpu::Operations {
                load: wgpu::LoadOp::Clear(colour),
                store: wgpu::StoreOp::Store,
            },
        })],
        ..Default::default()
    });
    drop(pass);
}

fn copy_layer(
    encoder: &mut wgpu::CommandEncoder,
    texture: &wgpu::Texture,
    layer: u32,
    staging: &wgpu::Buffer,
) {
    encoder.copy_texture_to_buffer(
        wgpu::TexelCopyTextureInfo {
            texture,
            mip_level: 0,
            origin: wgpu::Origin3d {
                x: 0,
                y: 0,
                z: layer,
            },
            aspect: wgpu::TextureAspect::All,
        },
        wgpu::TexelCopyBufferInfo {
            buffer: staging,
            layout: wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(256),
                rows_per_image: Some(4),
            },
        },
        wgpu::Extent3d {
            width: 4,
            height: 4,
            depth_or_array_layers: 1,
        },
    );
}

fn read_pixels(rig: &Rig, staging: &wgpu::Buffer) -> Vec<[u8; 4]> {
    let (sender, receiver) = std::sync::mpsc::channel();
    staging
        .slice(..)
        .map_async(wgpu::MapMode::Read, move |result| {
            let _ = sender.send(result);
        });
    rig.context
        .device()
        .poll(wgpu::PollType::wait_indefinitely())
        .unwrap();
    receiver.recv().unwrap().unwrap();
    let mapped = staging.slice(..).get_mapped_range().unwrap();
    let mut pixels = Vec::with_capacity(16);
    for row in 0..4 {
        for column in 0..4 {
            let at = row * 256 + column * 4;
            pixels.push(mapped[at..at + 4].try_into().unwrap());
        }
    }
    drop(mapped);
    staging.unmap();
    pixels
}

fn staging(rig: &Rig) -> wgpu::Buffer {
    rig.context.device().create_buffer(&wgpu::BufferDescriptor {
        label: Some("page pixel readback"),
        size: 1024,
        usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
        mapped_at_creation: false,
    })
}

fn draw(rig: &Rig, pages: &mut PageArrays<u32>, key: u32, colour: wgpu::Color) -> Vec<[u8; 4]> {
    let buffer = staging(rig);
    rig.context
        .submission()
        .prepare(rig.context.device(), |encoder, owner| {
            let layer = plan_page(rig, pages, key, owner);
            let texture = rig.targets.texture(PIXEL).unwrap();
            clear_layer(encoder, &texture, layer, colour);
            copy_layer(encoder, &texture, layer, &buffer);
            Ok::<_, worldrunner_render_post::FrameError>(())
        })
        .unwrap()
        .submit()
        .unwrap()
        .index()
        .unwrap();
    read_pixels(rig, &buffer)
}

fn capture_draw(
    rig: &Rig,
    pages: &mut PageArrays<u32>,
    key: u32,
    colour: wgpu::Color,
) -> Vec<[u8; 4]> {
    let buffer = staging(rig);
    rig.capture_target(
        PIXEL,
        |_, encoder, owner| {
            let layer = plan_page(rig, pages, key, owner);
            let texture = rig.targets.texture(PIXEL).unwrap();
            clear_layer(encoder, &texture, layer, colour);
            copy_layer(encoder, &texture, layer, &buffer);
        },
        |_, _, _| Ok(()),
    )
    .unwrap();
    read_pixels(rig, &buffer)
}

fn read_layer(rig: &Rig, layer: u32) -> Vec<[u8; 4]> {
    let buffer = staging(rig);
    let texture = rig.targets.texture(PIXEL).unwrap();
    rig.context
        .submission()
        .prepare(rig.context.device(), |encoder, _| {
            copy_layer(encoder, &texture, layer, &buffer);
            Ok::<_, worldrunner_render_post::FrameError>(())
        })
        .unwrap()
        .submit()
        .unwrap()
        .index()
        .unwrap();
    read_pixels(rig, &buffer)
}

#[test]
fn submitted_page_pixels_are_published_and_read_back() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let rig = Rig::new(&[target()]);
    let mut pages = arrays();
    assert_eq!(
        draw(&rig, &mut pages, 31, wgpu::Color::GREEN),
        vec![[0, 255, 0, 255]; 16]
    );
    assert_eq!(inspect(&rig, &mut pages, &[]).published(), &[(31, 0)]);
}

#[test]
fn recycled_page_pixels_change_only_after_its_submitted_write() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let rig = Rig::new(&[target()]);
    let mut pages = arrays();
    assert_eq!(
        draw(&rig, &mut pages, 1, wgpu::Color::RED),
        vec![[255, 0, 0, 255]; 16]
    );
    assert_eq!(inspect(&rig, &mut pages, &[]).published(), &[(1, 0)]);
    assert_eq!(
        draw(&rig, &mut pages, 2, wgpu::Color::BLUE),
        vec![[0, 0, 255, 255]; 16]
    );
    assert_eq!(inspect(&rig, &mut pages, &[]).published(), &[(2, 1)]);
    let plan = inspect(&rig, &mut pages, &[3]);
    assert_eq!(plan.pages(), &[(3, 0, None)]);
    assert_eq!(plan.published(), &[(2, 1)]);
    assert_eq!(read_layer(&rig, 0), vec![[255, 0, 0, 255]; 16]);
    assert_eq!(
        draw(&rig, &mut pages, 3, wgpu::Color::WHITE),
        vec![[255, 255, 255, 255]; 16]
    );
    assert_eq!(inspect(&rig, &mut pages, &[]).published(), &[(3, 0)]);
}

#[test]
fn first_segment_page_pixels_survive_a_submitted_capture() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let rig = Rig::new(&[target()]);
    let mut pages = arrays();
    assert_eq!(
        capture_draw(&rig, &mut pages, 41, wgpu::Color::WHITE),
        vec![[255, 255, 255, 255]; 16]
    );
    assert_eq!(inspect(&rig, &mut pages, &[]).published(), &[(41, 0)]);
}
