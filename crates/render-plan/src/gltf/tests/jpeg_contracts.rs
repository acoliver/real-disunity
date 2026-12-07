use super::{file_contracts::segment, hardening::textured_quad, *};

fn load_jpeg(jpeg: &[u8]) -> Result<GltfAsset, GltfError> {
    load_glb(&textured_quad("image/jpeg", jpeg), GltfOptions::default())
}

fn gray_sof(jpeg: &[u8]) -> usize {
    jpeg.windows(2)
        .position(|pair| pair == [0xff, 0xc0])
        .unwrap()
}

#[test]
fn jpeg_allows_extraneous_bytes_between_marker_segments() {
    let source = include_bytes!("../test-gray.jpg");
    let mut jpeg = source.to_vec();
    let sof = gray_sof(source);
    jpeg.splice(sof..sof, [0x7e, 0x05, 0x00, 0x01]);
    assert_eq!(
        load_jpeg(&jpeg).unwrap().textures(),
        load_jpeg(source).unwrap().textures()
    );
}

fn gray_jpeg_header(width: u8, app0: Option<&[u8]>) -> Vec<u8> {
    let mut jpeg = vec![0xff, 0xd8];
    if let Some(app0) = app0 {
        segment(&mut jpeg, 0xe0, app0);
    }
    segment(&mut jpeg, 0xc0, &[8, 0, 1, 0, width, 1, 1, 0x11, 0]);
    let mut quantization = [1; 65];
    quantization[0] = 0;
    segment(&mut jpeg, 0xdb, &quantization);
    jpeg
}

fn assert_jpeg_row(jpeg: &[u8], width: u32, gray: u8) {
    let asset = load_jpeg(jpeg).unwrap();
    let SceneTexture::Texels {
        width: w,
        height,
        bytes,
        ..
    } = &asset.textures()[0]
    else {
        panic!("expected decoded texels");
    };
    assert_eq!((*w, *height), (width, 1));
    assert_eq!(
        bytes[..width as usize * 4],
        [gray, gray, gray, 255].repeat(width as usize)
    );
}

#[test]
fn jpeg_avi1_app0_supplies_missing_default_huffman_tables() {
    let mut jpeg = gray_jpeg_header(1, Some(b"AVI1\0"));
    segment(&mut jpeg, 0xda, &[1, 1, 0, 0, 63, 0]);
    // Default luma tables: DC zero is 00, and the AC end-of-block is 1010.
    jpeg.extend([0b0010_1011, 0xff, 0xd9]);
    assert_jpeg_row(&jpeg, 1, 128);
}

#[test]
fn jpeg_loads_scan_with_restart_marker_and_stuffed_ff_byte() {
    let mut jpeg = gray_jpeg_header(16, None);
    let mut dc = [0; 18];
    dc[8] = 1;
    dc[17] = 8;
    segment(&mut jpeg, 0xc4, &dc);
    let mut ac = [0; 18];
    ac[0] = 0x10;
    ac[1] = 1;
    segment(&mut jpeg, 0xc4, &ac);
    segment(&mut jpeg, 0xdd, &[0, 1]);
    segment(&mut jpeg, 0xda, &[1, 1, 0, 0, 63, 0]);
    // Each block has an 8-bit DC code, a stuffed amplitude of +255, and an AC end-of-block.
    jpeg.extend([0, 0xff, 0, 0x7f, 0xff, 0xd0, 0, 0xff, 0, 0x7f, 0xff, 0xd9]);
    assert_jpeg_row(&jpeg, 16, 160);
}

#[test]
fn jpeg_decoder_unsupported_features_return_unsupported() {
    let source = include_bytes!("../test-gray.jpg");
    for (marker, payload, position, reason) in [
        (0xde, &[][..], 2, "Hierarchical"),
        (0xdf, &[0], 2, "Hierarchical"),
        (0xcc, &[0, 0], 2, "ArithmeticEntropyCoding"),
        (0xdc, &[0, 1], source.len() - 2, "DNL"),
    ] {
        let mut part = Vec::new();
        segment(&mut part, marker, payload);
        let mut jpeg = source.to_vec();
        jpeg.splice(position..position, part);
        assert_unsupported(load_jpeg(&jpeg), reason);
    }
}

#[test]
fn jpeg_precision_twelve_is_malformed_for_baseline_but_unsupported_for_extended() {
    let mut jpeg = include_bytes!("../test-gray.jpg").to_vec();
    let sof = gray_sof(&jpeg);
    jpeg[sof + 4] = 12;
    let error = load_jpeg(&jpeg).unwrap_err();
    assert!(
        matches!(&error, GltfError::Image { index: 0, reason } if reason.contains("precision")),
        "{error}"
    );
    jpeg[sof + 1] = 0xc1;
    assert_unsupported(load_jpeg(&jpeg), "12-bit");
}

#[test]
fn jpeg_second_frame_header_is_unsupported_hierarchical() {
    // A second baseline SOF after the first frame header names a second
    // (differential or hierarchical) frame, which the pinned decoder rejects.
    let mut jpeg = gray_jpeg_header(1, None);
    let mut dc = [0; 18];
    dc[8] = 1;
    dc[17] = 8;
    segment(&mut jpeg, 0xc4, &dc);
    let mut ac = [0; 18];
    ac[0] = 0x10;
    ac[1] = 1;
    segment(&mut jpeg, 0xc4, &ac);
    segment(&mut jpeg, 0xda, &[1, 1, 0, 0, 63, 0]);
    // A second baseline frame header before any scan data names a second
    // (hierarchical) frame, which the pinned decoder rejects.
    segment(&mut jpeg, 0xc0, &[8, 0, 1, 0, 1, 1, 1, 0x11, 0]);
    assert_unsupported(load_jpeg(&jpeg), "Hierarchical");
}

#[test]
fn jpeg_segment_length_past_the_data_is_a_segment_error() {
    // A DQT segment whose declared length runs past the bytes that follow is
    // malformed; the walk reports the segment length, not a panic.
    let mut jpeg = vec![0xff, 0xd8];
    segment(&mut jpeg, 0xdb, &[1; 8]);
    // Rewrite the DQT length to exceed the remaining bytes.
    let length_offset = jpeg.len() - 8 - 2;
    jpeg[length_offset..length_offset + 2].copy_from_slice(&0xffff_u16.to_be_bytes());
    let error = load_jpeg(&jpeg).unwrap_err();
    assert!(
        matches!(&error, GltfError::Image { index: 0, reason } if reason.contains("segment length")),
        "{error}"
    );
}

#[test]
fn jpeg_avi1_scan_selecting_table_two_is_undefined() {
    // AVI1 supplies default tables 0 and 1 only. A scan that selects table 2
    // names a table the decoder never defines, so the walk rejects it.
    let mut jpeg = gray_jpeg_header(1, Some(b"AVI1\0"));
    segment(&mut jpeg, 0xda, &[1, 1, 0x20, 0x00, 63, 0]);
    let error = load_jpeg(&jpeg).unwrap_err();
    assert!(
        matches!(&error, GltfError::Image { index: 0, reason } if reason.contains("Huffman")),
        "{error}"
    );
}

#[test]
fn jpeg_walk_consumes_two_tables_in_one_dht_and_one_dqt() {
    let mut jpeg = vec![0xff, 0xd8];
    segment(&mut jpeg, 0xc0, &[8, 0, 1, 0, 1, 1, 1, 0x11, 1]);
    // Both second entries are required: the scan uses AC table 0 and the
    // frame uses quantization table 1. The DC zero and AC EOB codes are both 0.
    let mut dht = Vec::new();
    for id in [0x00, 0x10] {
        let mut table = [0; 18];
        table[0] = id;
        table[1] = 1;
        dht.extend(table);
    }
    segment(&mut jpeg, 0xc4, &dht);
    let mut dqt = vec![1; 130];
    dqt[0] = 0;
    segment(&mut jpeg, 0xdb, &dqt);
    segment(&mut jpeg, 0xda, &[1, 1, 0, 0, 63, 0]);
    jpeg.extend([0b0011_1111, 0xff, 0xd9]);
    assert_jpeg_row(&jpeg, 1, 128);
}

#[test]
fn jpeg_progressive_ac_scan_needs_no_dc_table() {
    let mut jpeg = gray_jpeg_header(1, None);
    jpeg[3] = 0xc2;
    let mut ac = [0; 18];
    ac[0] = 0x10;
    ac[1] = 1;
    segment(&mut jpeg, 0xc4, &ac);
    segment(&mut jpeg, 0xda, &[1, 1, 0, 1, 63, 0]);
    jpeg.extend([0b0111_1111, 0xff, 0xd9]);
    assert_jpeg_row(&jpeg, 1, 128);
}

#[test]
fn jpeg_walk_skips_fill_bytes_before_a_marker() {
    let source = include_bytes!("../test-gray.jpg");
    let mut jpeg = source.to_vec();
    let sof = gray_sof(source);
    jpeg.splice(sof..sof, [0xff, 0xff]);
    assert_eq!(
        load_jpeg(&jpeg).unwrap().textures(),
        load_jpeg(source).unwrap().textures()
    );
}

#[test]
fn jpeg_walk_skips_a_trailing_restart_marker() {
    let source = include_bytes!("../test-gray.jpg");
    let mut jpeg = source.to_vec();
    jpeg.splice(source.len() - 2..source.len() - 2, [0xff, 0xd0]);
    assert_eq!(
        load_jpeg(&jpeg).unwrap().textures(),
        load_jpeg(source).unwrap().textures()
    );
}

#[test]
fn progressive_jpeg_marker_walk_limits_scan_count() {
    let mut jpeg = gray_jpeg_header(1, Some(b"AVI1\0"));
    let sof = gray_sof(&jpeg);
    jpeg[sof + 1] = 0xc2;
    let prefix = jpeg.len();
    for count in [127, 128, 129] {
        jpeg.truncate(prefix);
        for _ in 0..count {
            segment(&mut jpeg, 0xda, &[1, 1, 0, 0, 0, 0]);
            jpeg.push(0b0011_1111);
        }
        jpeg.extend([0xff, 0xd9]);
        let header = images::ImageInput {
            index: 0,
            bytes: &jpeg,
        }
        .jpeg_header();
        if count <= 128 {
            assert!(header.is_ok(), "{count}: {:?}", header.err());
        } else {
            assert!(
                matches!(header, Err(GltfError::Unsupported(reason)) if reason.contains("scan count"))
            );
        }
    }
}
