//! Reference cases read from JSON, and the timing diagnostic.
use super::*;
use serde_json::Value;
use std::time::{Duration, Instant};

fn reference() -> Value {
    serde_json::from_str(include_str!("../../../tests/data/engine-2d-reference.json")).unwrap()
}

fn word(value: &Value) -> u32 {
    u32::try_from(value.as_u64().unwrap()).unwrap()
}

fn byte(value: &Value) -> u8 {
    u8::try_from(value.as_u64().unwrap()).unwrap()
}

fn words(value: &Value) -> Vec<u32> {
    value
        .as_array()
        .unwrap()
        .iter()
        .map(|word| u32::try_from(word.as_u64().unwrap()).unwrap())
        .collect()
}

fn pairs(value: &Value) -> Vec<i32> {
    value
        .as_array()
        .unwrap()
        .iter()
        .map(|number| i32::try_from(number.as_i64().unwrap()).unwrap())
        .collect()
}

fn extent(value: &Value) -> [u32; 2] {
    let parts: Vec<u32> = value.as_array().unwrap().iter().map(word).collect();
    [parts[0], parts[1]]
}

fn sprite_from_json(value: &Value) -> Sprite {
    let clip_array = pairs(&value["clip"]);
    let clip = [clip_array[0], clip_array[1], clip_array[2], clip_array[3]];
    let origin_array = pairs(&value["origin"]);
    let origin = [origin_array[0], origin_array[1]];
    let size = extent(&value["size"]);
    let mode = match value["mode"].as_str().unwrap() {
        "opaque" => SpriteMode::Opaque,
        "key" => SpriteMode::ColourKey(word(&value["key"])),
        "palette" => SpriteMode::Palette {
            key: value["key"].as_u64().map(|key| u8::try_from(key).unwrap()),
            first: word(&value["palette"]),
        },
        other => panic!("unknown mode {other}"),
    };
    Sprite {
        first: word(&value["first"]),
        stride: word(&value["stride"]),
        size,
        origin,
        clip,
        mode,
    }
}

fn layer_from_json(value: &Value) -> Layer {
    match value["type"].as_str().unwrap() {
        "image" => {
            let clip_array = pairs(&value["clip"]);
            Layer::Image {
                first: word(&value["first"]),
                size: extent(&value["size"]),
                clip: [clip_array[0], clip_array[1], clip_array[2], clip_array[3]],
                low_byte_is_alpha: value["alpha"].as_bool().unwrap(),
                opacity: byte(&value["opacity"]),
                divisor: BlendDivisor::By255,
            }
        }
        "colour" => {
            let rgb: Vec<u8> = value["rgb"].as_array().unwrap().iter().map(byte).collect();
            Layer::Colour {
                rgb: [rgb[0], rgb[1], rgb[2]],
                opacity: byte(&value["opacity"]),
                divisor: BlendDivisor::By255,
            }
        }
        other => panic!("unknown layer type {other}"),
    }
}

#[test]
fn reference_sprite_cases() {
    let (device, queue) = crate::gpu_tests::gpu();
    for (index, case) in reference()["sprites"]
        .as_array()
        .unwrap()
        .iter()
        .enumerate()
    {
        let sprites: Vec<Sprite> = case["sprites"]
            .as_array()
            .unwrap()
            .iter()
            .map(sprite_from_json)
            .collect();
        let got = run_stamp(
            &device,
            &queue,
            &words(&case["source"]),
            &words(&case["destination"]),
            extent(&case["extent"]),
            &sprites,
        )
        .unwrap();
        assert_eq!(got, words(&case["expected"]), "sprite case {index}");
    }
}

#[test]
fn reference_layer_cases() {
    let (device, queue) = crate::gpu_tests::gpu();
    for (index, case) in reference()["layers"].as_array().unwrap().iter().enumerate() {
        let layers: Vec<Layer> = case["layers"]
            .as_array()
            .unwrap()
            .iter()
            .map(layer_from_json)
            .collect();
        let got = run_layers(
            &device,
            &queue,
            &words(&case["source"]),
            extent(&case["extent"]),
            &layers,
            case["flip"].as_bool().unwrap(),
        )
        .unwrap();
        let expected: Vec<u8> = case["expected"]
            .as_array()
            .unwrap()
            .iter()
            .flat_map(|pixel| pixel.as_array().unwrap().iter().map(byte))
            .collect();
        assert_eq!(got, expected, "layer case {index}");
    }
}

fn timing_sprites(side: [u32; 2], count: u32, extent: [u32; 2]) -> Vec<Sprite> {
    (0..count)
        .map(|i| {
            Sprite::opaque(
                i * side[0] * side[1],
                side[0],
                side,
                [
                    (i * 37 % (extent[0] - side[0])).cast_signed(),
                    (i * 53 % (extent[1] - side[1])).cast_signed(),
                ],
                [0, 0, extent[0].cast_signed(), extent[1].cast_signed()],
            )
        })
        .collect()
}

fn timing_layers(side: [u32; 2], count: u32, extent: [u32; 2]) -> Vec<Layer> {
    (0..count)
        .map(|i| Layer::Image {
            first: i * side[0] * side[1],
            size: side,
            clip: [0, 0, extent[0].cast_signed(), extent[1].cast_signed()],
            low_byte_is_alpha: false,
            opacity: 255,
            divisor: BlendDivisor::By255,
        })
        .collect()
}

/// Runs `record` once to warm up, then prints the mean of five timed runs.
fn print_timing(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    name: &str,
    record: impl Fn(&mut wgpu::CommandEncoder),
) {
    let mut totals = [Duration::ZERO; 2];
    for run in 0..6 {
        let start = Instant::now();
        let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
        record(&mut encoder);
        let recorded = start.elapsed();
        let start = Instant::now();
        queue.submit([encoder.finish()]);
        device.poll(wgpu::PollType::wait_indefinitely()).unwrap();
        if run > 0 {
            totals[0] += recorded;
            totals[1] += start.elapsed();
        }
    }
    println!(
        "{name}: CPU record {:?}/call; submit-to-idle {:?}/call",
        totals[0] / 5,
        totals[1] / 5
    );
}

#[test]
#[ignore = "timing diagnostic; run separately"]
fn integer_2d_pass_timing() {
    let (device, queue) = crate::gpu_tests::gpu();
    let extent = [1280u32, 960];
    let source = |side: [u32; 2], count: u32| {
        storage(
            &device,
            &vec![0xFF12_3456; (side[0] * side[1] * count) as usize],
        )
    };
    let destination = storage(&device, &vec![0; extent[0] as usize * extent[1] as usize]);
    let stamp = SpriteStampPass::new(&device);
    for (name, side, count) in [
        ("1024 one-pixel sprites", [1u32, 1], 1024u32),
        ("16 256x256 sprites", [256, 256], 16),
    ] {
        let pixels = source(side, count);
        let sprites = timing_sprites(side, count, extent);
        print_timing(&device, &queue, name, |encoder| {
            stamp
                .stamp(&device, encoder, &pixels, &destination, extent, &sprites)
                .unwrap();
        });
    }
    let (side, count) = ([320, 240], 16);
    let pixels = source(side, count);
    let layers = timing_layers(side, count, extent);
    let texture = output_texture(&device, extent);
    let composite = LayerCompositePass::new(&device);
    print_timing(&device, &queue, "16 320x240 layers", |encoder| {
        composite
            .compose(&device, encoder, &pixels, &texture, &layers, false)
            .unwrap();
    });
}
