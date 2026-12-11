use std::collections::BTreeMap;
use std::hint::black_box;
use std::sync::Arc;
use std::time::{Duration, Instant};

use worldrunner_world_simulation::graphics::snapshot_wire::{decode, encode};
use worldrunner_world_simulation::graphics::{
    GeneratedColour, GraphicsSnapshot, OffscreenWork, RendererMesh, RendererView, UiExtraUv,
    UiGeometry, UiVertex,
};
use worldrunner_world_simulation::presentation::Camera;
use worldrunner_world_simulation::{ComponentDesc, ObjectDesc, World, WorldSettings};

const SAMPLES: usize = 201;
const WORK_RECORDS: usize = 10_000;
const GENERATED_VERTICES: usize = 8_190;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let cases = [
        ("idle", GraphicsSnapshot::default()),
        ("command-heavy", command_heavy()),
        ("large-generated-canvas-sprite", generated_geometry()?),
    ];
    for (name, snapshot) in cases {
        measure(name, &snapshot)?;
    }
    Ok(())
}

fn command_heavy() -> GraphicsSnapshot {
    let work: Vec<_> = (0..WORK_RECORDS)
        .map(|index| OffscreenWork::SetGlobalKeyword {
            name: format!("GLOBAL_{index:05}"),
            enabled: index % 2 == 0,
        })
        .collect();
    GraphicsSnapshot {
        work: work.into(),
        ..GraphicsSnapshot::default()
    }
}

fn generated_geometry() -> Result<GraphicsSnapshot, Box<dyn std::error::Error>> {
    let mut world = World::new(WorldSettings::default())?;
    let object = world.create_object(ObjectDesc::default())?;
    let component = world.add_component(object, ComponentDesc::Camera(Camera::default()))?;
    let vertices = (0..GENERATED_VERTICES)
        .map(|index| UiVertex {
            position: [
                f32::from(u16::try_from(index).unwrap()),
                f32::from(u16::try_from(index % 97).unwrap()),
                0.0,
            ],
            normal: [0.0, 0.0, 1.0],
            uv: [
                f32::from(u16::try_from(index % 128).unwrap()) / 128.0,
                f32::from(u16::try_from(index % 64).unwrap()) / 64.0,
            ],
            color: [0.8, 0.6, 0.4, 1.0],
            extra_uv: UiExtraUv::default(),
        })
        .collect();
    let indices = (0..GENERATED_VERTICES)
        .step_by(3)
        .flat_map(|first| {
            let first = u32::try_from(first).expect("bounded fixture index");
            [first, first + 1, first + 2]
        })
        .collect();
    let geometry = Arc::new(UiGeometry::new(vertices, indices)?);
    let renderer = RendererView {
        local_to_world: [
            1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0,
        ],
        mesh: RendererMesh::Generated {
            component,
            geometry,
            tint: [1.0; 4],
            colour: GeneratedColour::CanvasGamma,
            sort_origin: [0.0; 3],
        },
        layer: 0,
        rendering_layer_mask: 1,
        shadow_casting_mode: 0,
        materials: Vec::new(),
        render_queue: None,
        sorting_layer: 0,
        sorting_order: 0,
        property_block: None,
        slot_blocks: BTreeMap::new(),
    };
    Ok(GraphicsSnapshot {
        renderers: vec![renderer].into(),
        ..GraphicsSnapshot::default()
    })
}

fn measure(name: &str, snapshot: &GraphicsSnapshot) -> Result<(), Box<dyn std::error::Error>> {
    let bytes = encode(snapshot)?;
    let encoded = sample(|| {
        black_box(encode(black_box(snapshot)).expect("fixture encodes"));
    });
    let decoded = sample(|| {
        black_box(decode(black_box(&bytes)).expect("encoded fixture decodes"));
    });
    println!(
        "{name}: bytes={} encode_median_ns={} encode_p95_ns={} decode_median_ns={} decode_p95_ns={}",
        bytes.len(),
        nanos(encoded.0),
        nanos(encoded.1),
        nanos(decoded.0),
        nanos(decoded.1),
    );
    Ok(())
}

fn sample(mut operation: impl FnMut()) -> (Duration, Duration) {
    for _ in 0..20 {
        operation();
    }
    let mut durations = Vec::with_capacity(SAMPLES);
    for _ in 0..SAMPLES {
        let start = Instant::now();
        operation();
        durations.push(start.elapsed());
    }
    durations.sort_unstable();
    let median = durations[SAMPLES / 2];
    let p95 = durations[(SAMPLES * 95).div_ceil(100) - 1];
    (median, p95)
}

fn nanos(duration: Duration) -> u128 {
    duration.as_nanos()
}
