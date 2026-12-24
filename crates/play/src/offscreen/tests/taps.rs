//! `--read-target` through the host's frame path on a real adapter (lavapipe in CI): the script
//! clears one render texture to red and then to green, and a read after each clear gives that
//! clear's result, in files that decode to it.

use std::path::Path;

use worldrunner_render_program::ids::TextureId;
use worldrunner_render_program::unity::offscreen::TapRead;
use worldrunner_render_program::unity::offscreen::frame::{
    Attachment, Attachments, Clear, Record, RenderDimension, RenderTextureSpec,
};

use super::super::adapter::Settling;
use super::super::flush::OffscreenHost;
use super::super::taps::listing;
use super::blit_material_gpu::fill;
use super::flush::host;
use super::gpu::{Quad, SIDE};
use super::support::{render_texture, snapshot, world};
use crate::TargetRead;
use crate::target_read::finish;

/// The record of `report` that the read at `record` found, if its label says it is `kind`.
fn is_kind(labels: &[(usize, String)], record: usize, kind: &str) -> bool {
    labels
        .iter()
        .any(|(index, label)| *index == record && label.starts_with(kind))
}

fn read(record: usize, directory: &Path) -> TargetRead {
    TargetRead {
        frame: 0,
        record,
        file: directory.join(format!("record{record}.png")),
    }
}

/// Runs `operations` as the one submission of a frame and waits for it.
fn submit(
    host: &mut OffscreenHost,
    operations: worldrunner_render_program::unity::offscreen::OffscreenOperations,
    context: Option<&super::super::raster_origin::OriginContext>,
    candidates: &[(TextureId, wgpu::Texture)],
) -> Vec<String> {
    let runtime = host.runtime_mut();
    let (device, authority) = (runtime.device().clone(), runtime.authority().clone());
    let mut encoder = authority.begin(&device).unwrap();
    let admitted = operations.admit(&encoder).unwrap();
    let raster_lines = context.map_or_else(Vec::new, |context| {
        super::super::raster_origin::report_lines_admitted(&admitted, context, candidates)
    });
    admitted.encode_authored(&mut encoder).unwrap();
    let submission = encoder.finish().submit().unwrap();
    device
        .poll(wgpu::PollType::Wait {
            submission_index: Some(submission.index().unwrap()),
            timeout: None,
        })
        .unwrap();
    raster_lines
}

struct Taken {
    taps: Vec<TapRead>,
    labels: Vec<(usize, String)>,
    raster_lines: Vec<String>,
    has_origin: bool,
    texture: TextureId,
}

fn frame_with_reads(host: &mut OffscreenHost, reads: &[TargetRead]) -> Taken {
    let mut world = world();
    let drawn = render_texture(&mut world, [SIDE, SIDE]);
    fill(&mut world, drawn, [1.0, 0.0, 0.0, 1.0]);
    fill(&mut world, drawn, [0.0, 1.0, 0.0, 1.0]);
    let frame = host
        .frame((&snapshot(&mut world)).into(), &Quad, Settling::Wait, reads)
        .unwrap();
    let context = frame.report.raster_origin.clone();
    let mut operations = frame.built.unwrap().operations;
    let taps = operations.take_taps();
    let raster_lines = submit(host, operations, context.as_ref(), &frame.raster_candidates);
    Taken {
        taps,
        labels: frame.report.reads,
        raster_lines,
        has_origin: context.is_some(),
        texture: super::super::ids::render_texture(drawn),
    }
}

fn assert_raster_rows_keep_slot_then_entry_order(lines: &[String]) {
    let first_detail = lines
        .iter()
        .position(|line| line.contains("kind=attachment") || line.contains("kind=draw"))
        .expect("raster details are present");
    assert!(
        lines[..first_detail]
            .iter()
            .all(|line| line.contains("kind=color"))
    );
    assert!(
        lines[first_detail..]
            .iter()
            .all(|line| { !line.contains("kind=color") })
    );
    let detail_origins: Vec<_> = lines[first_detail..]
        .iter()
        .filter(|line| line.contains("kind=attachment"))
        .map(|line| {
            if line.contains("original-record=0") {
                0
            } else {
                1
            }
        })
        .collect();
    assert_eq!(detail_origins, [0, 1]);
}

const RED: [u8; 4] = [255, 0, 0, 255];
const GREEN: [u8; 4] = [0, 255, 0, 255];
#[test]
fn ordinary_frame_without_reads_has_no_raster_diagnostic_context() {
    let directory = tempfile::tempdir().unwrap();
    let mut host = host(directory.path());
    let taken = frame_with_reads(&mut host, &[]);
    assert!(!taken.has_origin);
    assert!(taken.raster_lines.is_empty());
}

#[test]
fn a_read_after_each_of_two_clears_gives_that_clears_result() {
    let directory = tempfile::tempdir().unwrap();
    let mut host = host(directory.path());
    let reads: Vec<_> = (0..6)
        .map(|record| read(record, directory.path()))
        .collect();
    let taken = frame_with_reads(&mut host, &reads);
    let clears: Vec<_> = taken
        .raster_lines
        .iter()
        .filter(|line| line.contains("stage=offscreen clear") && line.contains("kind=color"))
        .collect();
    assert_eq!(clears.len(), 2, "{:?}", taken.raster_lines);
    for (record, line) in clears.into_iter().enumerate() {
        assert!(line.contains("frame 0"), "{line}");
        assert!(
            line.contains(&format!("original-record={record}")),
            "{line}"
        );
        assert!(
            line.contains("source-id-trust=known-stage+occurrence"),
            "{line}"
        );
        assert!(line.contains("slot=0 kind=color"), "{line}");
        assert!(
            line.contains(&format!("texture=#{}", taken.texture.0)),
            "{line}"
        );
        assert!(line.contains("mips: 0..1, layers: 0..1"), "{line}");
    }
    let effects: Vec<_> = taken
        .raster_lines
        .iter()
        .filter(|line| line.contains("stage=offscreen clear") && line.contains("kind=attachment"))
        .collect();
    assert_eq!(effects.len(), 2, "{:?}", taken.raster_lines);
    assert!(effects.iter().all(|line| {
        line.contains("load=ClearColor")
            && line.contains("store=Store")
            && line.contains("resolve=none")
    }));
    let device = host.runtime_mut().device().clone();
    let clears: Vec<_> = taken
        .taps
        .into_iter()
        .filter(|tap| is_kind(&taken.labels, tap.record, "Clear"))
        .collect();
    assert_raster_rows_keep_slot_then_entry_order(&taken.raster_lines);
    assert_eq!(clears.len(), 2, "{:?}", taken.labels);
    let texels = (SIDE * SIDE) as usize;
    for (tap, expected) in clears.into_iter().zip([RED, GREEN]) {
        let image = tap.colour.unwrap().bytes(&device);
        assert!(
            image.chunks_exact(4).all(|texel| texel == expected),
            "record {} holds {:?}",
            tap.record,
            &image[..4]
        );
        assert_eq!(image.len(), texels * 4);
    }
}

#[test]
fn finishing_writes_each_read_and_names_every_refusal() {
    let directory = tempfile::tempdir().unwrap();
    let mut host = host(directory.path());
    let mut reads: Vec<_> = (0..4)
        .map(|record| read(record, directory.path()))
        .collect();
    reads.push(read(99, directory.path()));
    let taken = frame_with_reads(&mut host, &reads);
    let device = host.runtime_mut().device().clone();
    let clear_records: Vec<usize> = (0..4)
        .filter(|record| is_kind(&taken.labels, *record, "Clear"))
        .collect();
    assert_eq!(clear_records.len(), 2, "{:?}", taken.labels);
    let finished = finish(&reads, &taken.labels, taken.taps, &device, "no tap");
    for (record, expected) in clear_records.into_iter().zip([RED, GREEN]) {
        let file = directory.path().join(format!("record{record}.png"));
        let decoder =
            png::Decoder::new(std::io::BufReader::new(std::fs::File::open(&file).unwrap()));
        let mut reader = decoder.read_info().unwrap();
        let mut rgba = vec![0; reader.output_buffer_size().unwrap()];
        let info = reader.next_frame(&mut rgba).unwrap();
        assert_eq!(info.color_type, png::ColorType::Rgba);
        assert!(
            rgba.chunks_exact(4).all(|texel| texel == expected),
            "record {record}"
        );
    }
    assert!(
        finished
            .refusals
            .iter()
            .any(|refusal| refusal.contains("record 99") && refusal.contains("past")),
        "{:?}",
        finished.refusals
    );
    assert!(finished.unwritten >= 1);
    assert!(
        finished
            .refusals
            .iter()
            .any(|refusal| refusal.contains("depth") && refusal.contains("no depth buffer")),
        "a colour-only target names its missing depth: {:?}",
        finished.refusals
    );
}

fn spec(id: u64, size: [u32; 2], graphics_format: u32, depth_bits: u8) -> RenderTextureSpec {
    RenderTextureSpec {
        id: TextureId(id),
        size,
        dimension: RenderDimension::D2,
        graphics_format,
        depth_bits,
        depth_stencil_format: 0,
        mips: 1,
        srgb: false,
        generation: 0,
    }
}

fn clear_of(color: u64, depth: Option<u64>) -> Record {
    let attachment = |texture| Attachment {
        texture: TextureId(texture),
        mip: 0,
    };
    Record::Clear {
        target: Attachments::single(Some(attachment(color)), depth.map(attachment)),
        clear: Clear::default(),
    }
}

#[test]
fn a_listing_names_a_depth_attachment_that_is_another_texture_than_the_target() {
    let textures = [
        spec(0x10, [1280, 720], 48, 0),
        spec(0x11, [1280, 720], 0, 32),
    ];
    let line = listing(119, 8, &clear_of(0x10, Some(0x11)), &textures);
    assert_eq!(
        line,
        "[gpu] frame 119 record 8 Clear target #10 1280x720 format 48 depth 0 \
         depth attachment #11 1280x720 format 0 depth 32"
    );
}

#[test]
fn a_listing_adds_nothing_when_the_depth_is_the_targets_own_or_absent() {
    let textures = [spec(0x10, [1280, 720], 48, 32)];
    let own = listing(119, 8, &clear_of(0x10, Some(0x10)), &textures);
    assert_eq!(
        own,
        "[gpu] frame 119 record 8 Clear target #10 1280x720 format 48 depth 32"
    );
    assert_eq!(listing(119, 8, &clear_of(0x10, None), &textures), own);
}
