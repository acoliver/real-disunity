//! What a block transfer or a readback asked of game resources refuses before anything is
//! recorded, on a device that records nothing.
use super::{GameBlockDestination, GameLevel, GameResourceError, GameResources, GameTexture};
use crate::compositor::game::resources::SharedTextures;
use crate::compositor::game::{GameTargets, TargetDeclaration, TargetExtent, TargetStore};
use crate::compositor::{GameBufferDeclaration, GameBufferUsage, GameTextureDeclaration};
use std::sync::Arc;
use worldrunner_render_gpu::configuration::AllocationBudget;
use worldrunner_render_gpu::submission::SubmissionAuthority;
use worldrunner_render_program::runtime::BlockSource;

/// A device that accepts every format, and two stores of resources on it.
fn device() -> (wgpu::Device, SubmissionAuthority) {
    let (device, queue) = wgpu::Device::noop(&wgpu::DeviceDescriptor {
        required_features: wgpu::Features::TEXTURE_COMPRESSION_BC,
        ..wgpu::DeviceDescriptor::default()
    });
    (device, SubmissionAuthority::new(queue))
}

fn store(device: &wgpu::Device, authority: &SubmissionAuthority) -> GameResources {
    GameResources::new(device, authority, SharedTextures::default())
}

/// A zeroed 16 x 16 texture of `format`, two layers of four mips.
fn declare(resources: &GameResources, label: &str, format: wgpu::TextureFormat) -> GameTexture {
    resources
        .declare_texture(&GameTextureDeclaration {
            label,
            format,
            size: [16, 16, 2],
            dimension: wgpu::TextureViewDimension::D2Array,
            mip_levels: 4,
            texels: None,
        })
        .unwrap()
}

/// One block image texel of the runtime, the source of a BC5 transfer.
fn source(resources: &GameResources) -> BlockSource {
    let texture = resources
        .runtime()
        .create_texture_2d("blocks", [1, 1], wgpu::TextureFormat::Rgba32Uint, &[0; 16])
        .unwrap();
    BlockSource {
        texture,
        mip: 0,
        layer: 0,
        origin: [0, 0],
        extent: [1, 1],
    }
}

fn into(texture: GameTexture, layer: u32, mip: u32) -> GameBlockDestination {
    GameBlockDestination {
        texture,
        mip,
        layer,
        extent: [(16 >> mip).max(1), (16 >> mip).max(1)],
    }
}

/// The targets a game declared: a two-layer `R32Float` target and a two-layer, two-mip BC4
/// copy target that can be read back, and an `R32Float` target that cannot.
fn targets(device: &wgpu::Device) -> GameTargets {
    let declarations = [
        TargetDeclaration::new(
            "probe.float",
            wgpu::TextureFormat::R32Float,
            TargetExtent::Fixed([8, 4]),
        )
        .layers(2)
        .with_usage(wgpu::TextureUsages::COPY_SRC),
        TargetDeclaration::new(
            "probe.pages",
            wgpu::TextureFormat::Bc4RUnorm,
            TargetExtent::Fixed([8, 4]),
        )
        .layers(2)
        .mips(2)
        .with_usage(wgpu::TextureUsages::COPY_SRC),
        TargetDeclaration::new(
            "probe.plain",
            wgpu::TextureFormat::R32Float,
            TargetExtent::Fixed([8, 4]),
        ),
    ];
    GameTargets::new(Arc::new(TargetStore::build(
        device,
        None,
        &declarations,
        [8, 4],
    )))
}

/// The label and reason of a refused readback.
fn readback<T: std::fmt::Debug>(result: Result<T, GameResourceError>) -> (String, String) {
    match result {
        Err(GameResourceError::Readback { label, reason }) => (label, reason),
        other => panic!("expected a refused readback, got {other:?}"),
    }
}

/// The label and reason of a refused transfer.
fn transfer(result: Result<(), GameResourceError>) -> (String, String) {
    match result {
        Err(GameResourceError::Transfer { label, reason }) => (label, reason),
        other => panic!("expected a refused transfer, got {other:?}"),
    }
}

#[test]
fn a_handle_of_another_store_is_refused() {
    let (device, authority) = device();
    let (ours, theirs) = (store(&device, &authority), store(&device, &authority));
    let texture = declare(&theirs, "theirs", wgpu::TextureFormat::Bc5RgUnorm);
    let foreign = Err(GameResourceError::Foreign("game texture"));
    assert_eq!(
        ours.read_back_texture(texture, GameLevel::default())
            .map(|_| ()),
        foreign
    );
    assert_eq!(
        ours.transfer_block_image(&source(&ours), into(texture, 0, 0)),
        foreign
    );
    let ticket = theirs
        .read_back_texture(texture, GameLevel::default())
        .unwrap();
    assert_eq!(
        ours.take_read_back(ticket),
        Err(GameResourceError::Foreign("game readback"))
    );
    assert_eq!(theirs.take_read_back(ticket), Ok(None), "not copied yet");
}

#[test]
fn a_level_outside_the_texture_or_target_is_refused_by_name() {
    let (device, authority) = device();
    let resources = store(&device, &authority);
    let pages = declare(&resources, "pages", wgpu::TextureFormat::Bc5RgUnorm);
    let level = |layer, mip| GameLevel { layer, mip };
    let (label, reason) = readback(resources.read_back_texture(pages, level(0, 4)));
    assert_eq!(label, "pages");
    assert!(reason.contains("mip 4"), "{reason}");
    let (label, reason) = readback(resources.read_back_texture(pages, level(2, 3)));
    assert_eq!(label, "pages");
    assert!(reason.contains("layer 2"), "{reason}");
    let blocks = source(&resources);
    let (label, reason) = transfer(resources.transfer_block_image(&blocks, into(pages, 0, 4)));
    assert_eq!(label, "pages");
    assert!(reason.contains("mip 4"), "{reason}");
    let (label, reason) = transfer(resources.transfer_block_image(&blocks, into(pages, 2, 3)));
    assert_eq!(label, "pages");
    assert!(reason.contains("layer 2"), "{reason}");
    let targets = targets(&device);
    let (label, reason) =
        readback(resources.read_back_target(&targets, "probe.float", level(1, 1)));
    assert_eq!(label, "probe.float");
    assert!(reason.contains("mip 1"), "{reason}");
    let (label, reason) =
        readback(resources.read_back_target(&targets, "probe.pages", level(1, 2)));
    assert_eq!(label, "probe.pages");
    assert!(reason.contains("mip 2"), "{reason}");
    let (label, reason) =
        readback(resources.read_back_target(&targets, "probe.float", level(2, 0)));
    assert_eq!(label, "probe.float");
    assert!(reason.contains("layer 2"), "{reason}");
    let (label, _) = readback(resources.read_back_target(&targets, "probe.none", level(0, 0)));
    assert_eq!(
        label, "probe.none",
        "an undeclared target is refused by name"
    );
    assert!(resources.read_back_texture(pages, level(1, 3)).is_ok());
    assert!(
        resources
            .read_back_target(&targets, "probe.float", level(1, 0))
            .is_ok()
    );
    assert!(
        resources
            .read_back_target(&targets, "probe.pages", level(1, 1))
            .is_ok()
    );
}

#[test]
fn a_format_or_target_that_cannot_be_read_back_is_refused_by_name() {
    let (device, authority) = device();
    let resources = store(&device, &authority);
    let depth = resources
        .declare_texture(&GameTextureDeclaration {
            label: "depth",
            format: wgpu::TextureFormat::Depth24Plus,
            size: [4, 4, 1],
            dimension: wgpu::TextureViewDimension::D2,
            mip_levels: 1,
            texels: None,
        })
        .unwrap();
    let (label, reason) = readback(resources.read_back_texture(depth, GameLevel::default()));
    assert_eq!(label, "depth");
    assert!(reason.contains("Depth24Plus"), "{reason}");
    let targets = targets(&device);
    let (label, reason) =
        readback(resources.read_back_target(&targets, "probe.plain", GameLevel::default()));
    assert_eq!(label, "probe.plain");
    assert!(reason.contains("COPY_SRC"), "{reason}");
    let colour = declare(&resources, "colour", wgpu::TextureFormat::Rgba8Unorm);
    let (label, reason) =
        transfer(resources.transfer_block_image(&source(&resources), into(colour, 0, 0)));
    assert_eq!(label, "colour");
    assert!(reason.contains("not block-compressed"), "{reason}");
}

#[test]
fn game_resources_keep_their_configuration_generation_across_replacement() {
    use worldrunner_render_gpu::configuration::{AllocationSet, Configuration};
    let (device, authority) = device();
    let allocations = || {
        let mut set = AllocationSet::default();
        set.external("test", 16);
        set
    };
    let create = || {
        let game = store(&device, &authority);
        let feature = game.clone();
        assert_eq!(feature.renderer_generation(), None);
        let config = Configuration::new(
            &authority,
            game,
            allocations(),
            &device.limits(),
            AllocationBudget(64),
        )
        .unwrap();
        config.current().install_generation(config.generation());
        assert_eq!(feature.renderer_generation(), Some(0));
        config
    };
    let terrain = create();
    let mut other = create();
    let pending = other.current().clone();
    let refused = store(&device, &authority);
    assert!(
        other
            .replace(&device.limits(), allocations(), || Err(()))
            .is_err()
    );
    assert_eq!(other.generation(), 0);
    assert_eq!(refused.renderer_generation(), None);
    other
        .replace(&device.limits(), allocations(), || Ok::<_, ()>(refused))
        .unwrap();
    other.current().install_generation(other.generation());
    assert_eq!(other.current().renderer_generation(), Some(1));
    assert_eq!(pending.renderer_generation(), Some(0));
    authority
        .prepare(&device, |_, frame| {
            assert!(
                terrain
                    .current()
                    .runtime()
                    .authority()
                    .same_authority(frame.authority())
            );
            assert_eq!(
                terrain.current().renderer_generation(),
                Some(terrain.generation())
            );
            assert_eq!(terrain.generation(), 0);
            Ok::<_, ()>(())
        })
        .unwrap()
        .submit()
        .unwrap()
        .index()
        .unwrap();
}

#[test]
fn game_resources_can_be_created_from_a_gpu_context() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = crate::device::GpuContext::shared_for_test().unwrap();
    let resources = GameResources::for_context(&context);
    let handle = resources
        .declare_buffer(&GameBufferDeclaration {
            label: "declared context buffer",
            usage: GameBufferUsage::Uniform,
            contents: &[1, 2, 3, 4],
        })
        .unwrap();
    assert!(
        resources
            .import_buffer(
                worldrunner_render_program::binding::EngineSemantic::named("context buffer"),
                handle,
            )
            .is_ok()
    );
}

#[test]
fn declared_buffer_readback_returns_its_initial_contents() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = crate::device::GpuContext::shared_for_test().unwrap();
    let resources = GameResources::for_context(&context);
    let buffer = resources
        .declare_buffer(&GameBufferDeclaration {
            label: "readback test buffer",
            usage: GameBufferUsage::Uniform,
            contents: &[4, 3, 2, 1],
        })
        .unwrap();
    assert_eq!(&resources.read_buffer(buffer).unwrap()[..4], &[4, 3, 2, 1]);
}

#[path = "resource_work_frame_tests.rs"]
mod frame_tests;
