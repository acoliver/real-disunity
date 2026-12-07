use std::ops::Range;

use super::{hardening::textured_quad, *};

type Chunk = ([u8; 4], Vec<u8>);

fn png_ranges(png: &[u8]) -> Vec<Range<usize>> {
    let mut ranges = Vec::new();
    let mut start = 8;
    while start < png.len() {
        let size = u32::from_be_bytes(png[start..start + 4].try_into().unwrap()) as usize;
        ranges.push(start..start + size + 12);
        start += size + 12;
    }
    ranges
}

fn chunks(png: &[u8]) -> Vec<Chunk> {
    png_ranges(png)
        .into_iter()
        .map(|r| {
            (
                png[r.start + 4..r.start + 8].try_into().unwrap(),
                png[r.start + 8..r.end - 4].to_vec(),
            )
        })
        .collect()
}

fn assemble(chunks: &[Chunk]) -> Vec<u8> {
    let mut encoded = b"\x89PNG\r\n\x1a\n".to_vec();
    for (kind, data) in chunks {
        let start = encoded.len() + 4;
        encoded.extend_from_slice(&u32::try_from(data.len()).unwrap().to_be_bytes());
        encoded.extend_from_slice(kind);
        encoded.extend_from_slice(data);
        encoded.extend_from_slice(&crc32fast::hash(&encoded[start..]).to_be_bytes());
    }
    encoded
}

fn encode(color: png::ColorType, depth: png::BitDepth, pixels: &[u8]) -> Vec<u8> {
    let mut bytes = Vec::new();
    let mut encoder = png::Encoder::new(&mut bytes, 1, 1);
    encoder.set_color(color);
    encoder.set_depth(depth);
    if color == png::ColorType::Indexed {
        encoder.set_palette(vec![255, 0, 0, 0, 255, 0]);
        encoder.set_trns(vec![42]);
    }
    let mut writer = encoder.write_header().unwrap();
    writer.write_image_data(pixels).unwrap();
    writer.finish().unwrap();
    bytes
}

pub(super) fn rgba(texel: [u8; 4]) -> Vec<u8> {
    encode(png::ColorType::Rgba, png::BitDepth::Eight, &texel)
}

fn indexed(index: u8) -> Vec<u8> {
    encode(png::ColorType::Indexed, png::BitDepth::One, &[index << 7])
}

fn load(png: &[u8]) -> Result<GltfAsset, GltfError> {
    load_glb(&textured_quad("image/png", png), GltfOptions::default())
}

fn rejected(png: &[u8], case: &str) {
    assert!(
        matches!(load(png), Err(GltfError::Image { index: 0, .. })),
        "{case}"
    );
}

#[test]
fn png_rejects_invalid_palettes() {
    let source = indexed(0);
    for colors in [vec![], vec![0; 5], vec![0; 9]] {
        let mut parts = chunks(&source);
        parts[1].1 = colors;
        rejected(&assemble(&parts), "empty, incomplete or over-depth palette");
    }
    let mut parts = chunks(&source);
    parts.drain(1..3);
    rejected(&assemble(&parts), "indexed image without PLTE");
    for (color, pixel) in [
        (png::ColorType::Grayscale, vec![0]),
        (png::ColorType::GrayscaleAlpha, vec![0, 255]),
    ] {
        let mut parts = chunks(&encode(color, png::BitDepth::Eight, &pixel));
        parts.insert(1, (*b"PLTE", vec![0; 3]));
        rejected(&assemble(&parts), "greyscale image with PLTE");
    }
}

#[test]
fn png_rejects_illegal_transparency_lengths_and_colour_types() {
    for alpha in [vec![], vec![0; 3]] {
        let mut parts = chunks(&indexed(0));
        parts[2].1 = alpha;
        rejected(&assemble(&parts), "empty or longer than the palette");
    }
    for (color, pixel, lengths) in [
        (png::ColorType::Grayscale, vec![0], [1, 3]),
        (png::ColorType::Rgb, vec![0; 3], [5, 7]),
        (png::ColorType::GrayscaleAlpha, vec![0, 255], [2, 6]),
        (png::ColorType::Rgba, vec![0, 0, 0, 255], [2, 6]),
    ] {
        for length in lengths {
            let mut parts = chunks(&encode(color, png::BitDepth::Eight, &pixel));
            parts.insert(1, (*b"tRNS", vec![0; length]));
            rejected(&assemble(&parts), "tRNS incompatible with colour type");
        }
    }
}

#[test]
fn png_requires_pixel_chunk_order_and_unique_metadata() {
    let parts = chunks(&indexed(0));
    let [ihdr, plte, trns, idat, iend] = parts.as_slice() else {
        panic!("unexpected fixture chunks");
    };
    let text = (*b"tEXt", b"key\0value".to_vec());
    for (case, order) in [
        ("IHDR first", vec![&text, ihdr, plte, trns, idat, iend]),
        ("duplicate IHDR", vec![ihdr, ihdr, plte, trns, idat, iend]),
        ("PLTE before tRNS", vec![ihdr, trns, plte, idat, iend]),
        ("PLTE before IDAT", vec![ihdr, idat, plte, trns, iend]),
        ("tRNS before IDAT", vec![ihdr, plte, idat, trns, iend]),
        ("duplicate PLTE", vec![ihdr, plte, plte, idat, iend]),
        ("duplicate tRNS", vec![ihdr, plte, trns, trns, idat, iend]),
        (
            "IDAT consecutive",
            vec![ihdr, plte, idat, &text, idat, iend],
        ),
        ("IDAT required", vec![ihdr, plte, iend]),
        ("IEND last", vec![ihdr, plte, idat, iend, &text]),
        ("IEND required", vec![ihdr, plte, idat]),
    ] {
        rejected(
            &assemble(&order.into_iter().cloned().collect::<Vec<_>>()),
            case,
        );
    }
    let mut split = parts;
    let rest = split[3].1.split_off(2);
    split.insert(4, (*b"IDAT", rest));
    assert!(load(&assemble(&split)).is_ok());
}

#[test]
fn png_rejects_bad_crc_on_each_retained_chunk_including_trns() {
    let png = indexed(0);
    for range in png_ranges(&png) {
        let mut bad = png.clone();
        bad[range.end - 1] ^= 1;
        rejected(&bad, "retained chunk with damaged CRC");
    }
}

#[test]
fn png_rejects_missing_indexed_palette_entries() {
    for (depth, packed) in [
        (png::BitDepth::One, 0x80),
        (png::BitDepth::Two, 0x40),
        (png::BitDepth::Four, 0x10),
        (png::BitDepth::Eight, 0x01),
    ] {
        let mut parts = chunks(&encode(png::ColorType::Indexed, depth, &[packed]));
        parts[1].1.truncate(3);
        assert_missing_palette_entry(&parts);
    }
}

fn assert_missing_palette_entry(parts: &[Chunk]) {
    assert!(matches!(
        load(&assemble(parts)),
        Err(GltfError::Image { index: 0, reason }) if reason.contains("palette index")
    ));
}

#[test]
fn png_checks_only_actual_indices_after_unfiltering_adam7_rows() {
    let mut parts = chunks(&indexed(0));
    parts[0].1[..4].copy_from_slice(&9_u32.to_be_bytes());
    parts[0].1[4..8].copy_from_slice(&2_u32.to_be_bytes());
    parts[0].1[12] = 1;
    parts[1].1.truncate(3);
    // Passes 1, 2, 4, 6 and 7: each row has one data byte except the last, which has two.
    // Pass 1 also has a row with two bits. Its unused padding names missing entries.
    let mut rows = [0, 0x3f, 0, 0, 0, 0, 0, 0, 1, 0, 0x7f];
    parts[3].1 = stored_zlib(&rows);
    load(&assemble(&parts)).unwrap();
    rows[10] = 0x80;
    parts[3].1 = stored_zlib(&rows);
    assert_missing_palette_entry(&parts);
}

#[test]
fn png_checks_indices_after_reversing_the_scanline_filter() {
    let mut parts = chunks(&encode(png::ColorType::Indexed, png::BitDepth::Eight, &[0]));
    parts[0].1[..4].copy_from_slice(&2_u32.to_be_bytes());
    parts[3].1 = stored_zlib(&[1, 1, 255]);
    load(&assemble(&parts)).unwrap();
    parts[3].1 = stored_zlib(&[1, 1, 1]);
    assert_missing_palette_entry(&parts);
}

#[test]
fn png_chunk_mutations_do_not_panic() {
    const TRIALS: usize = 2_000;
    let mut rgba_chunks = chunks(&rgba([127, 13, 255, 255]));
    rgba_chunks.insert(1, (*b"PLTE", vec![0; 6]));
    for (fixture, source) in [
        ("indexed PNG", indexed(0)),
        ("RGBA PNG with palette", assemble(&rgba_chunks)),
    ] {
        load(&source).unwrap();
        let ranges = png_ranges(&source);
        let mut rng = 0x368e_8a3f_u32;
        for trial in 0..TRIALS {
            rng = rng.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            let range = ranges[(rng >> 8) as usize % ranges.len()].clone();
            let mut bad = source.clone();
            match trial % 6 {
                0 => bad[range.start..range.start + 4]
                    .copy_from_slice(&(rng >> (rng & 31)).to_be_bytes()),
                1 => bad[range.start + 4 + (rng as usize & 3)] ^= 1 << (rng >> 2 & 7),
                2 => bad.truncate(range.start + 1 + rng as usize % (range.len() - 1)),
                3 => bad[range.end - 1 - (rng as usize & 3)] ^= 1 << (rng >> 2 & 7),
                4 if range.len() > 12 => {
                    let payload = range.start + 8..range.end - 4;
                    let byte = payload.start + (rng as usize >> 8) % payload.len();
                    bad[byte] ^= 1 << (rng & 7);
                    let crc = crc32fast::hash(&bad[range.start + 4..range.end - 4]);
                    bad[range.end - 4..range.end].copy_from_slice(&crc.to_be_bytes());
                }
                _ => {
                    let mut parts = chunks(&source);
                    parts
                        .iter_mut()
                        .find(|(kind, _)| kind == b"PLTE")
                        .unwrap()
                        .1
                        .pop();
                    bad = assemble(&parts);
                }
            }
            assert_mutation_does_not_panic(
                || load(&bad),
                format_args!("{fixture}, trial {trial}, seed {rng:#010x}, chunk {range:?}"),
            );
        }
    }
}

// A single uncompressed zlib block keeps the tiny test streams independent of the inflater.
fn stored_zlib(scanlines: &[u8]) -> Vec<u8> {
    let length = u16::try_from(scanlines.len()).unwrap();
    let mut stream = vec![0x78, 0x01, 0x01];
    stream.extend(length.to_le_bytes());
    stream.extend((!length).to_le_bytes());
    stream.extend(scanlines);
    let (a, b) = scanlines.iter().fold((1_u32, 0_u32), |(a, b), &byte| {
        let a = (a + u32::from(byte)) % 65_521;
        (a, (b + a) % 65_521)
    });
    stream.extend((b << 16 | a).to_be_bytes());
    stream
}

#[test]
fn png_checks_zlib_end_and_exact_scanline_length_independently_of_chunk_crc() {
    let clean = stored_zlib(&[0, 1, 2, 3, 255]);
    let mut parts = chunks(&rgba([1, 2, 3, 255]));
    parts[1].1 = clean.clone();
    load(&assemble(&parts)).unwrap();
    let mut wrong_checksum = clean.clone();
    *wrong_checksum.last_mut().unwrap() ^= 1;
    for (case, data) in [
        (
            "incomplete PNG zlib stream",
            clean[..clean.len() - 4].to_vec(),
        ),
        ("invalid PNG zlib Adler-32", wrong_checksum),
        ("too few PNG scanline bytes", stored_zlib(&[0, 1, 2, 3])),
        (
            "too many PNG scanline bytes",
            stored_zlib(&[0, 1, 2, 3, 255, 0]),
        ),
        (
            "bytes after PNG zlib stream",
            [clean.as_slice(), &[0]].concat(),
        ),
    ] {
        let mut parts = parts.clone();
        parts[1].1 = data;
        assert!(
            matches!(load(&assemble(&parts)), Err(GltfError::Image { index: 0, reason }) if reason == case),
            "{case}"
        );
    }
}

#[test]
fn png_accepts_packed_adam7_rows_with_empty_passes_and_split_trailer() {
    let mut parts = chunks(&indexed(0));
    parts[0].1[..4].copy_from_slice(&3_u32.to_be_bytes());
    parts[0].1[4..8].copy_from_slice(&2_u32.to_be_bytes());
    parts[0].1[12] = 1;
    // Passes 1, 4, 6 and 7 each have one packed row, including the filter byte.
    let stream = stored_zlib(&[0; 8]);
    parts.splice(3..4, stream.iter().map(|&byte| (*b"IDAT", vec![byte])));
    load(&assemble(&parts)).unwrap();
}

#[test]
fn png_checks_transparency_sample_values_against_the_bit_depth() {
    for (color, depth, pixels, valid, invalid) in [
        (
            png::ColorType::Grayscale,
            png::BitDepth::One,
            vec![0],
            vec![0, 1],
            vec![0, 2],
        ),
        (
            png::ColorType::Rgb,
            png::BitDepth::Eight,
            vec![0; 3],
            vec![0, 255, 0, 0, 0, 0],
            vec![0, 0, 1, 0, 0, 0],
        ),
    ] {
        let mut parts = chunks(&encode(color, depth, &pixels));
        parts.insert(1, (*b"tRNS", valid));
        load(&assemble(&parts)).unwrap();
        parts[1].1 = invalid;
        rejected(&assemble(&parts), "tRNS sample above IHDR bit depth");
    }
}

const ADAM7_WIDTH: usize = 33;
const ADAM7_HEIGHT: usize = 19;
const PALETTE: [[u8; 4]; 2] = [[255, 0, 0, 42], [0, 255, 0, 255]];

fn interlaced_index(x: usize, y: usize) -> usize {
    ((x / 3) + (y / 2)) % PALETTE.len()
}

fn interlaced_indexed() -> Vec<u8> {
    let mut parts = chunks(&encode(png::ColorType::Indexed, png::BitDepth::Eight, &[0]));
    parts[0].1[..4].copy_from_slice(&u32::try_from(ADAM7_WIDTH).unwrap().to_be_bytes());
    parts[0].1[4..8].copy_from_slice(&u32::try_from(ADAM7_HEIGHT).unwrap().to_be_bytes());
    parts[0].1[12] = 1;
    let mut scanlines = Vec::new();
    for (x_start, y_start, x_step, y_step) in [
        (0, 0, 8, 8),
        (4, 0, 8, 8),
        (0, 4, 4, 8),
        (2, 0, 4, 4),
        (0, 2, 2, 4),
        (1, 0, 2, 2),
        (0, 1, 1, 2),
    ] {
        for y in (y_start..ADAM7_HEIGHT).step_by(y_step) {
            scanlines.push(0);
            for x in (x_start..ADAM7_WIDTH).step_by(x_step) {
                scanlines.push(u8::try_from(interlaced_index(x, y)).unwrap());
            }
        }
    }
    parts[3].1 = stored_zlib(&scanlines);
    assemble(&parts)
}

#[test]
fn embedded_png_payload_mutations_repair_chunk_crc() {
    let interlaced = interlaced_indexed();
    let asset = load(&interlaced).unwrap();
    let SceneTexture::Texels { bytes, .. } = &asset.textures()[0] else {
        panic!("expected decoded texels");
    };
    let expected: Vec<_> = (0..ADAM7_HEIGHT)
        .flat_map(|y| (0..ADAM7_WIDTH).flat_map(move |x| PALETTE[interlaced_index(x, y)]))
        .collect();
    assert_eq!(bytes[..expected.len()], expected);

    for (fixture, png) in [
        ("RGBA PNG", png_fixture()),
        ("33x19 Adam7 indexed PNG", interlaced),
    ] {
        mutate_png_payload(fixture, &png);
    }
}

fn mutate_png_payload(fixture: &str, png: &[u8]) {
    let mut parts = chunks(png);
    let locations: Vec<_> = parts
        .iter()
        .enumerate()
        .flat_map(|(chunk, (_, data))| (0..data.len()).map(move |byte| (chunk, byte)))
        .collect();
    let mut seed = 0x45f1_57cc_u32;
    for trial in 0..2_000 {
        seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        let (chunk, byte) = locations[(seed >> 8) as usize % locations.len()];
        let bit = 1 << (seed & 7);
        parts[chunk].1[byte] ^= bit;
        let bad = assemble(&parts);
        parts[chunk].1[byte] ^= bit;
        assert_mutation_does_not_panic(
            || load(&bad),
            format_args!("{fixture}, trial {trial}, seed {seed:#010x}, chunk {chunk}, byte {byte}"),
        );
    }
}
