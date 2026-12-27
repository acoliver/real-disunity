//! A draw list encoded again unchanged replays render bundles. Drawing it that way must give the
//! pixels of recording its draws one by one, across the state a bundle cannot carry (stencil
//! reference, viewport, scissor), multisampling, a read-only depth-stencil attachment and a
//! dynamic-offset group. Draws whose pipeline uses the stencil reference stay between the
//! bundles, recorded one by one.
use crate::bridge_support::*;
use wgpu::util::DeviceExt;
use worldrunner_render_gpu::submission::SubmissionAuthority;
use worldrunner_render_post::{AttachmentLoad, FrameConfig, Readback, contracts::*};

const SIZE: u32 = 8;
const DEPTH_STENCIL: wgpu::TextureFormat = wgpu::TextureFormat::Depth24PlusStencil8;
const COLORS: [[f32; 4]; 6] = [
    [1., 0., 0., 1.],
    [0., 1., 0., 1.],
    [0., 0., 1., 1.],
    [1., 1., 0., 1.],
    [0., 1., 1., 1.],
    [1., 0., 1., 1.],
];
const FRAGMENT_SOLID: &str =
    "@fragment fn fs() -> @location(0) vec4<f32> { return vec4<f32>(0.2, 0.2, 0.2, 1.); }";
const FRAGMENT_UNIFORM: &str = "@group(0) @binding(0) var<uniform> color: vec4<f32>; @fragment fn fs() -> @location(0) vec4<f32> { return color; }";

fn attachment_texture(
    device: &wgpu::Device,
    format: wgpu::TextureFormat,
    samples: u32,
) -> wgpu::Texture {
    device.create_texture(&wgpu::TextureDescriptor {
        label: Some("bundle fixture"),
        size: wgpu::Extent3d {
            width: SIZE,
            height: SIZE,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: samples,
        dimension: wgpu::TextureDimension::D2,
        format,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT
            | wgpu::TextureUsages::TEXTURE_BINDING
            | if samples == 1 && !format.has_depth_aspect() {
                wgpu::TextureUsages::COPY_SRC
            } else {
                wgpu::TextureUsages::empty()
            },
        view_formats: &[],
    })
}

fn stencil_face(
    compare: wgpu::CompareFunction,
    pass_op: wgpu::StencilOperation,
) -> wgpu::StencilFaceState {
    wgpu::StencilFaceState {
        compare,
        fail_op: wgpu::StencilOperation::Keep,
        depth_fail_op: wgpu::StencilOperation::Keep,
        pass_op,
    }
}

/// A draw of the whole target, with the stencil test `face` and write mask `write_mask`.
fn stencil_draw(
    device: &wgpu::Device,
    fragment: &str,
    groups: Vec<CheckedBindings>,
    samples: u32,
    face: wgpu::StencilFaceState,
    write_mask: u32,
) -> CheckedDraw {
    let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: None,
        source: wgpu::ShaderSource::Wgsl(format!("{VERTEX} {fragment}").into()),
    });
    let mut descriptor = descriptor(&module, samples);
    descriptor.depth_stencil = Some(wgpu::DepthStencilState {
        format: DEPTH_STENCIL,
        depth_write_enabled: Some(false),
        depth_compare: Some(wgpu::CompareFunction::Always),
        stencil: wgpu::StencilState {
            front: face,
            back: face,
            read_mask: 0xff,
            write_mask,
        },
        bias: wgpu::DepthBiasState::default(),
    });
    CheckedDraw::new(device, &descriptor, groups, 0..3, 0..1).unwrap()
}

struct Scene {
    registry: ResourceRegistry,
    operations: Vec<TypedOperation>,
    /// The single-sample texture the scene ends in.
    output: wgpu::Texture,
}

/// Pass one writes the stencil of the first versions of the targets.
fn stencil_write(
    device: &wgpu::Device,
    samples: u32,
    color: CheckedView,
    resolve: Option<CheckedView>,
    depth: CheckedView,
) -> TypedOperation {
    // Pass one writes the stencil: 1 on the left half, 2 on the top right quarter, and grey
    // color wherever it draws.
    let write_stencil = |reference| {
        stencil_draw(
            device,
            FRAGMENT_SOLID,
            Vec::new(),
            samples,
            stencil_face(
                wgpu::CompareFunction::Always,
                wgpu::StencilOperation::Replace,
            ),
            0xff,
        )
        .with_stencil_reference(reference)
    };
    let first = RasterPass {
        id: id("bundle stencil write"),
        colors: vec![Some(ColorAttachment {
            view: color,
            before: None,
            load: AttachmentLoad::ClearColor(wgpu::Color::BLACK),
            store: wgpu::StoreOp::Store,
            resolve,
        })],
        depth: Some(DepthAttachment {
            view: depth,
            before: None,
            load: AttachmentLoad::ClearDepth(1.0),
            store: wgpu::StoreOp::Store,
            read_only: false,
        }),
        uses: vec![].into(),
        bindings: vec![],
    };
    let draws = vec![
        write_stencil(1).with_scissor([0, 0, 4, 8]),
        write_stencil(2).with_scissor([4, 0, 4, 4]),
    ];
    TypedOperation::new(
        first.id,
        TypedWork::Draws {
            pass: first,
            draws: draws.into(),
        },
    )
}

/// Pass two reads the stencil the first pass left, with the depth-stencil attachment read-only.
fn stencil_read_pass(
    color: CheckedView,
    resolve: Option<CheckedView>,
    depth: CheckedView,
) -> RasterPass {
    RasterPass {
        id: id("bundle stencil read"),
        colors: vec![Some(ColorAttachment {
            view: color,
            before: Some(1),
            load: AttachmentLoad::Load,
            store: wgpu::StoreOp::Store,
            resolve,
        })],
        depth: Some(DepthAttachment {
            view: depth,
            before: Some(1),
            load: AttachmentLoad::Load,
            store: wgpu::StoreOp::Store,
            read_only: true,
        }),
        uses: vec![].into(),
        bindings: vec![],
    }
}

/// The colors, one per dynamic-offset slot of `alignment` bytes.
fn color_uniforms(device: &wgpu::Device, alignment: u32) -> wgpu::Buffer {
    let mut bytes = vec![0_u8; alignment as usize * (COLORS.len() - 1) + 16];
    for (slot, color) in COLORS.into_iter().enumerate() {
        let offset = slot * alignment as usize;
        bytes[offset..offset + 16].copy_from_slice(&color.map(f32::to_le_bytes).concat());
    }
    device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
        label: None,
        contents: &bytes,
        usage: wgpu::BufferUsages::UNIFORM,
    })
}

/// The draws of pass two and the uniform reads they declare.
fn stencil_read_draws(
    device: &wgpu::Device,
    registry: &mut ResourceRegistry,
    samples: u32,
) -> (Vec<CheckedDraw>, Vec<BufferUse>) {
    // Pass two reads the stencil with a read-only depth-stencil attachment and colors by it,
    // one dynamic offset of one uniform buffer per color.
    let alignment = device.limits().min_uniform_buffer_offset_alignment;
    let uniform = color_uniforms(device, alignment);
    let uniform_key = registry
        .import_buffer(&uniform, ResourceLifetime::PersistentMutable, Some(0))
        .unwrap();
    let uniform_view = registry.buffer_view(uniform_key, 0..16, 0).unwrap();
    let mut declarations = Vec::new();
    let mut colored = |slot: u32, compare: wgpu::CompareFunction| {
        let binding = BufferBinding {
            binding: 0,
            visibility: wgpu::ShaderStages::FRAGMENT,
            view: uniform_view.clone(),
            kind: BufferBindingKind::Uniform,
            dynamic_offset: Some(slot * alignment),
        };
        declarations.push(BufferUse::read(
            binding.effective().unwrap(),
            BufferUseKind::Uniform,
        ));
        let group = CheckedBindings::build_with_buffers(device, registry, &[], &[binding]).unwrap();
        stencil_draw(
            device,
            FRAGMENT_UNIFORM,
            vec![group],
            samples,
            stencil_face(compare, wgpu::StencilOperation::Keep),
            0,
        )
    };
    let tested = wgpu::CompareFunction::Equal;
    let red = colored(0, tested).with_stencil_reference(1);
    let green = colored(1, tested)
        .with_stencil_reference(2)
        .with_scissor([2, 0, 6, 6]);
    let blue = colored(2, tested)
        .with_stencil_reference(1)
        .with_viewport([0.0, 0.0, 4.0, 4.0]);
    // The stencil-tested draws are recorded one by one. The draws after them have no stencil
    // test, so they go into bundles that split where the scissor, the viewport and the
    // reference change; the last one repeats the state of the one before.
    let always = wgpu::CompareFunction::Always;
    let yellow = colored(3, always)
        .with_viewport([0.0, 0.0, 8.0, 8.0])
        .with_scissor([0, 6, 8, 2]);
    let cyan = colored(4, always).with_viewport([4.0, 4.0, 4.0, 4.0]);
    let magenta = colored(5, always)
        .with_stencil_reference(3)
        .with_viewport([0.0, 0.0, 8.0, 8.0])
        .with_scissor([0, 0, 8, 1]);
    let draws = vec![
        red,
        green,
        blue.clone(),
        blue,
        yellow,
        cyan,
        magenta.clone(),
        magenta,
    ];
    (draws, declarations)
}

fn scene(device: &wgpu::Device, samples: u32) -> Scene {
    let mut registry = ResourceRegistry::default();
    let color = attachment_texture(device, wgpu::TextureFormat::Rgba8Unorm, samples);
    let resolve =
        (samples > 1).then(|| attachment_texture(device, wgpu::TextureFormat::Rgba8Unorm, 1));
    let depth = attachment_texture(device, DEPTH_STENCIL, samples);
    let output = resolve.clone().unwrap_or_else(|| color.clone());
    // Each pass writes a new version of the color target and the resolve target.
    let color_key = view(&mut registry, &color, 0, 1).allocation();
    let resolve_key = resolve
        .as_ref()
        .map(|texture| view(&mut registry, texture, 0, 1).allocation());
    let depth_key = view(&mut registry, &depth, 0, 1).allocation();
    let range = TextureRange::single(0, 0, wgpu::TextureAspect::All);
    let at = |registry: &ResourceRegistry, key, version| {
        registry.view(key, range.clone(), version).unwrap()
    };

    let write = stencil_write(
        device,
        samples,
        at(&registry, color_key, 1),
        resolve_key.map(|key| at(&registry, key, 1)),
        at(&registry, depth_key, 1),
    );

    let (draws, declarations) = stencil_read_draws(device, &mut registry, samples);
    let second = stencil_read_pass(
        at(&registry, color_key, 2),
        resolve_key.map(|key| at(&registry, key, 2)),
        at(&registry, depth_key, 1),
    );
    let mut reader = TypedOperation::new(
        second.id,
        TypedWork::Draws {
            pass: second,
            draws: draws.into(),
        },
    );
    reader.buffers = declarations.into();
    Scene {
        registry,
        operations: vec![write, reader],
        output,
    }
}

fn submit(device: &wgpu::Device, authority: &SubmissionAuthority, scene: &Scene) -> Vec<u8> {
    execute(device, authority, &scene.registry, &scene.operations);
    Readback::new(
        device,
        &worldrunner_render_gpu::census::MemoryCensus::new(),
        FrameConfig::new([SIZE, SIZE], wgpu::TextureFormat::Rgba8Unorm, 1),
        1 << 16,
    )
    .unwrap()
    .read(device, authority, &scene.output)
    .unwrap()
}

#[cfg(feature = "test-support")]
fn counts() -> (usize, usize, usize) {
    let stats = worldrunner_render_post::contracts::encode_stats::take();
    (
        stats.draws_recorded,
        stats.bundles_built,
        stats.bundles_executed,
    )
}

fn replayed_bundles_draw_what_the_draws_drew(samples: u32) {
    let (device, authority) = gpu();
    let scene = scene(&device, samples);
    #[cfg(feature = "test-support")]
    counts();
    let one_by_one = submit(&device, &authority, &scene);
    #[cfg(feature = "test-support")]
    assert_eq!(counts(), (10, 0, 0), "the first encode records every draw");
    let bundled = submit(&device, &authority, &scene);
    #[cfg(feature = "test-support")]
    assert_eq!(
        counts(),
        (6, 3, 3),
        "the second encode records the stencil draws and replays three bundles: scissor, viewport, reference"
    );
    let reused = submit(&device, &authority, &scene);
    #[cfg(feature = "test-support")]
    assert_eq!(counts(), (6, 0, 3));

    assert_bundle_pixels(&one_by_one, &bundled, &reused);
}

fn assert_bundle_pixels(one_by_one: &[u8], bundled: &[u8], reused: &[u8]) {
    let colors: std::collections::HashSet<_> = one_by_one.chunks(4).collect();
    assert!(
        colors.len() >= 7,
        "black, red, green, blue, yellow, cyan and magenta all appear: {colors:?}"
    );
    assert_eq!(bundled, one_by_one);
    assert_eq!(reused, one_by_one);
}

#[test]
fn bundles_draw_what_the_draws_drew_across_state_changes_and_dynamic_offsets() {
    replayed_bundles_draw_what_the_draws_drew(1);
}

#[test]
fn bundles_draw_what_the_draws_drew_with_four_samples() {
    replayed_bundles_draw_what_the_draws_drew(4);
}
