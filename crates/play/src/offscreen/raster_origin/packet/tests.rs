use worldrunner_render_post::contracts::{
    AllocationKey, CheckedView, ColorAttachment, CompiledOperations, RasterId, RasterPass,
    ResourceLifetime, ResourceRegistry, ResourceUse, Semantic, TextureCopy, TextureRange,
    TypedOperation, TypedWork, UseKind,
};
use worldrunner_render_post::{AttachmentLoad, ProgramImports, StageId};

struct Rig {
    device: wgpu::Device,
    _queue: wgpu::Queue,
    registry: ResourceRegistry,
    source: AllocationKey,
    target: AllocationKey,
}

impl Rig {
    fn new() -> Self {
        let (device, queue) = wgpu::Device::noop(&wgpu::DeviceDescriptor {
            label: Some("packet diagnostics fixture"),
            ..wgpu::DeviceDescriptor::default()
        });
        let mut registry = ResourceRegistry::default();
        let source = import_texture(
            &device,
            &mut registry,
            wgpu::TextureUsages::COPY_SRC,
            Some(0),
        );
        let target = import_texture(
            &device,
            &mut registry,
            wgpu::TextureUsages::COPY_DST | wgpu::TextureUsages::TEXTURE_BINDING,
            None,
        );
        Self {
            device,
            _queue: queue,
            registry,
            source,
            target,
        }
    }

    fn view(&self, key: AllocationKey, version: u32) -> CheckedView {
        self.registry
            .view(
                key,
                TextureRange::single(0, 0, wgpu::TextureAspect::All),
                version,
            )
            .unwrap()
    }

    fn copy(&self, name: &'static str, version: u32) -> TypedOperation {
        TypedOperation::new(
            id(name),
            TypedWork::CopyTexture {
                source: TextureCopy::whole(self.view(self.source, 0)),
                destination: TextureCopy::whole(self.view(self.target, version)),
            },
        )
    }

    fn raw_raster(&mut self) -> TypedOperation {
        let target = import_texture(
            &self.device,
            &mut self.registry,
            wgpu::TextureUsages::RENDER_ATTACHMENT,
            None,
        );
        let pass = RasterPass {
            id: id("raw-raster"),
            colors: vec![Some(ColorAttachment {
                view: self.view(target, 1),
                before: None,
                load: AttachmentLoad::ClearColor(wgpu::Color::BLACK),
                store: wgpu::StoreOp::Store,
                resolve: None,
            })],
            depth: None,
            uses: Vec::new().into(),
            bindings: Vec::new(),
        };
        TypedOperation::new(pass.id, TypedWork::Raster(pass))
    }

    fn compile(&self, ops: Vec<TypedOperation>, reads: Vec<ResourceUse>) -> CompiledOperations {
        self.registry
            .compile_operations_with_reads(&self.device, ops, reads)
            .unwrap()
    }

    fn imports<'a>(&'a self, packet: &'a CompiledOperations) -> ProgramImports<'a> {
        ProgramImports {
            registry: &self.registry,
            original_packet: Some(packet),
            final_reads: packet.trailing_reads(),
        }
    }
}

fn import_texture(
    device: &wgpu::Device,
    registry: &mut ResourceRegistry,
    usage: wgpu::TextureUsages,
    initial: Option<u32>,
) -> AllocationKey {
    let texture = device.create_texture(&wgpu::TextureDescriptor {
        label: None,
        size: wgpu::Extent3d {
            width: 4,
            height: 4,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::Rgba8Unorm,
        usage,
        view_formats: &[],
    });
    registry
        .import(
            &texture,
            ResourceLifetime::FrameLocal,
            Semantic::Unspecified,
            initial,
            &[],
        )
        .unwrap()
}

fn id(name: &'static str) -> RasterId {
    RasterId::new(StageId::new(name, 0), 0)
}

fn assert_contains(lines: &[String], expected: &str) {
    assert!(
        lines.iter().any(|line| line.contains(expected)),
        "missing {expected:?}: {lines:?}"
    );
}

fn assert_unused_unavailable(lines: &[String], expected: &str) {
    assert_contains(lines, expected);
    assert!(
        !lines
            .iter()
            .flat_map(|line| line.split("unused=").skip(1))
            .any(|value| value.starts_with(|c: char| c.is_ascii_digit())),
        "unexpected unused count: {lines:?}"
    );
}

#[test]
fn reports_two_writes_and_the_detached_read_without_changing_the_packet() {
    let rig = Rig::new();
    let read = ResourceUse::read(rig.view(rig.target, 2), UseKind::Sampled);
    let packet = rig.compile(
        vec![rig.copy("write-z", 1), rig.copy("write-a", 2)],
        vec![read],
    );
    let lines = super::lines(7, rig.imports(&packet), Some(&[]));
    for expected in [
        "frame=7",
        "peak=2",
        "first=0 last=2",
        "from=0 to=2",
        "from=1 to=2",
        "unused=1",
        "unused-candidate stage=write-z level=0 occurrence=0",
        "trailing-consumer=2",
    ] {
        assert_contains(&lines, expected);
    }
    assert!(
        lines.iter().all(|line| !line.starts_with("[gpu]")),
        "{lines:?}"
    );
    assert_eq!(
        packet.ids().collect::<Vec<_>>(),
        [id("write-z"), id("write-a")]
    );
    let [read] = packet.trailing_reads() else {
        panic!("expected exactly one detached read");
    };
    assert_eq!(
        (read.view.allocation(), read.view.version()),
        (rig.target, 2)
    );
    assert_eq!(
        packet.unused_outputs(&rig.registry, &[]).unwrap(),
        [id("write-z")]
    );
}

#[test]
fn one_external_target_protects_both_writes() {
    let rig = Rig::new();
    let packet = rig.compile(vec![rig.copy("first", 1), rig.copy("second", 2)], vec![]);
    assert_eq!(
        packet.unused_outputs(&rig.registry, &[]).unwrap(),
        [id("first"), id("second")]
    );
    let lines = super::lines(7, rig.imports(&packet), Some(&[rig.target]));
    assert_contains(&lines, "unused=0");
}

#[test]
fn unknown_exports_suppress_a_known_unused_producer() {
    let rig = Rig::new();
    let packet = rig.compile(vec![rig.copy("unused-copy", 1)], vec![]);
    let imports = rig.imports(&packet);
    assert_contains(&super::lines(7, imports, Some(&[])), "unused=1");
    assert_unused_unavailable(
        &super::lines(7, imports, None),
        "unused=unavailable reason=exports",
    );
}

#[test]
fn raw_raster_callback_suppresses_unused_regardless_of_exports() {
    let mut rig = Rig::new();
    let raster = rig.raw_raster();
    let packet = rig.compile(vec![rig.copy("copy", 1), raster], vec![]);
    for external in [None, Some(&[][..]), Some(&[rig.target][..])] {
        let lines = super::lines(7, rig.imports(&packet), external);
        assert_unused_unavailable(&lines, "unused=unavailable reason=callback");
    }
}

#[test]
fn reports_a_missing_original_packet() {
    let registry = ResourceRegistry::default();
    let imports = ProgramImports {
        registry: &registry,
        original_packet: None,
        final_reads: &[],
    };
    assert_contains(&super::lines(7, imports, Some(&[])), "packet=unavailable");
}
