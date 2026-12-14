//! A take measures where its time goes only while measurements are on.
use super::*;
use crate::graphics::{ComputeKernel, ShaderSource, TakePhase, WorldRenderTexture, WorldSampler};
use crate::presentation::Light;
use crate::{LocalTransform, MeshFilter, ObjectDesc, WorldSettings};
use glam::Vec3;

const PHASE_NAMES: [&str; 17] = [
    "total",
    "drain",
    "attach",
    "textures",
    "changes",
    "cameras",
    "lights",
    "renderer_scan",
    "renderer_refresh",
    "renderer_rebuild",
    "materials",
    "buffers",
    "compute",
    "global_environment",
    "copy_renderers",
    "copy_resources",
    "ui_materials",
];

struct Frame {
    world: World,
    mover: ObjectHandle,
    camera: ComponentHandle,
    target: RenderTextureId,
    compute: ComputeShaderId,
}

fn object(world: &mut World) -> ObjectHandle {
    world.create_object(ObjectDesc::default()).unwrap()
}

/// A camera, a light and two renderers whose material binds a four-byte buffer that a compute
/// dispatch also writes.
fn frame() -> Frame {
    let mut world = World::new(WorldSettings::default()).unwrap();
    let camera_object = object(&mut world);
    let camera = world
        .add_component(camera_object, ComponentDesc::Camera(Camera::default()))
        .unwrap();
    let light_object = object(&mut world);
    world
        .add_component(light_object, ComponentDesc::Light(Light::default()))
        .unwrap();
    let target = world
        .create_render_texture(WorldRenderTexture {
            width: 8,
            height: 8,
            format: 8,
            depth_bits: 0,
            depth_stencil_format: 0,
            mip_count: 1,
            srgb: false,
            dimension: 2,
            volume_depth: 1,
            auto_generate_mips: false,
            sampler: WorldSampler::default(),
            generation: 0,
        })
        .unwrap();
    let shader = world
        .create_shader(WorldShader {
            name: "Test".into(),
            source: None,
        })
        .unwrap();
    let material = world.create_material(shader).unwrap();
    let mover = object(&mut world);
    for object in [object(&mut world), mover] {
        add_renderer(&mut world, object, material);
    }
    let compute = world
        .create_compute_shader(WorldComputeShader {
            name: "Compute".into(),
            source: ShaderSource {
                file: "test.assets".into(),
                path_id: 1,
            },
            kernels: vec![ComputeKernel {
                name: "Main".into(),
                thread_group_size: Some([1, 1, 1]),
            }],
            generation: 0,
        })
        .unwrap();
    let buffer = world.create_compute_buffer(1, 4, 0).unwrap();
    world
        .bind_compute_buffer(compute, 0, "_Output".into(), buffer)
        .unwrap();
    world.set_compute_buffer_data(buffer, 0, &[7; 4]).unwrap();
    Frame {
        world,
        mover,
        camera,
        target,
        compute,
    }
}

fn add_renderer(world: &mut World, object: ObjectHandle, material: MaterialId) {
    world
        .add_component(
            object,
            ComponentDesc::MeshFilter(MeshFilter {
                mesh: 3,
                drawn_mesh: 3,
            }),
        )
        .unwrap();
    world
        .add_component(
            object,
            ComponentDesc::MeshRenderer(MeshRenderer {
                material_count: 1,
                slot_materials: vec![Some(material)],
                ..Default::default()
            }),
        )
        .unwrap();
}

impl Frame {
    fn queue(&mut self) {
        self.world
            .record_offscreen(OffscreenWork::CameraRender {
                camera: self.camera,
                target: self.target,
            })
            .unwrap();
        self.world
            .dispatch_compute(self.compute, 0, [1, 1, 1])
            .unwrap();
    }

    fn take(&mut self) -> crate::graphics::GraphicsMeasurements {
        self.queue();
        GraphicsSnapshot::take(&mut self.world).unwrap();
        self.world.take_graphics_measurements().unwrap()
    }
}

fn parts_ns(metrics: &crate::graphics::GraphicsMeasurements) -> u64 {
    metrics
        .phases()
        .filter(|(phase, _)| !matches!(phase, TakePhase::Total | TakePhase::UiMaterials))
        .map(|(_, ns)| ns)
        .sum()
}

#[test]
fn a_first_take_records_every_phase_and_the_phases_fit_in_the_total() {
    let mut scene = frame();
    scene.world.enable_graphics_measurements();
    let metrics = scene.take();

    let names: Vec<_> = metrics.phases().map(|(phase, _)| phase.name()).collect();
    assert_eq!(names, PHASE_NAMES);
    for phase in [
        TakePhase::Total,
        TakePhase::Drain,
        TakePhase::Cameras,
        TakePhase::Lights,
        TakePhase::RendererRebuild,
        TakePhase::Materials,
        TakePhase::Buffers,
        TakePhase::Compute,
        TakePhase::CopyRenderers,
        TakePhase::CopyResources,
    ] {
        assert!(
            metrics.phase_ns(phase) > 0,
            "{} was not timed",
            phase.name()
        );
    }
    assert!(parts_ns(&metrics) <= metrics.phase_ns(TakePhase::Total));
    assert_eq!(
        metrics.cbuf_bytes_cloned, 0,
        "the retained table and the snapshot share the world's contents"
    );
}

#[test]
fn a_moved_renderer_is_timed_as_a_refresh_and_not_a_rebuild() {
    let mut scene = frame();
    scene.world.enable_graphics_measurements();
    scene.take();
    let mover = scene.mover;
    scene
        .world
        .set_local_transform(
            mover,
            LocalTransform {
                translation: Vec3::X,
                ..Default::default()
            },
        )
        .unwrap();
    let metrics = scene.take();

    assert!(metrics.phase_ns(TakePhase::RendererScan) > 0);
    assert!(metrics.phase_ns(TakePhase::RendererRefresh) > 0);
    assert_eq!(metrics.phase_ns(TakePhase::RendererRebuild), 0);
    assert!(parts_ns(&metrics) <= metrics.phase_ns(TakePhase::Total));
}

#[test]
fn without_measurements_a_take_records_nothing() {
    let mut scene = frame();
    scene.queue();
    GraphicsSnapshot::take(&mut scene.world).unwrap();
    assert!(scene.world.take_graphics_measurements().is_none());
}

#[test]
fn a_take_with_materials_times_the_ui_materials_outside_the_total() {
    let mut scene = frame();
    scene.world.enable_graphics_measurements();
    scene.queue();
    let shader = scene
        .world
        .create_shader(WorldShader {
            name: "Ui".into(),
            source: None,
        })
        .unwrap();
    let panel = scene.world.create_material(shader).unwrap();
    let taken = GraphicsSnapshot::take_with_materials(&mut scene.world, [panel]).unwrap();
    let metrics = scene.world.take_graphics_measurements().unwrap();

    assert!(taken.materials.contains_key(&panel));
    assert!(metrics.phase_ns(TakePhase::UiMaterials) > 0);
    assert!(metrics.phase_ns(TakePhase::Total) > 0);
    assert!(parts_ns(&metrics) <= metrics.phase_ns(TakePhase::Total));
}
