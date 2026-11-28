use worldrunner_texture::{TextureArtifact, TextureError, TextureFormat, TextureSemantic};

const FOOTER_SIGNATURE: &[u8; 18] = b"TRUEVISION-XFILE.\0";

fn header(image_type: u8, width: u16, height: u16, bits: u8, descriptor: u8) -> Vec<u8> {
    let mut bytes = vec![0_u8; 18];
    bytes[2] = image_type;
    bytes[12..14].copy_from_slice(&width.to_le_bytes());
    bytes[14..16].copy_from_slice(&height.to_le_bytes());
    bytes[16] = bits;
    bytes[17] = descriptor;
    bytes
}

fn tga(image_type: u8, width: u16, height: u16, bits: u8, descriptor: u8, data: &[u8]) -> Vec<u8> {
    let mut bytes = header(image_type, width, height, bits, descriptor);
    bytes.extend_from_slice(data);
    bytes
}

fn footer(extension: u32, developer: u32) -> Vec<u8> {
    let mut bytes = extension.to_le_bytes().to_vec();
    bytes.extend_from_slice(&developer.to_le_bytes());
    bytes.extend_from_slice(FOOTER_SIGNATURE);
    bytes
}

fn decode(bytes: &[u8]) -> Result<TextureArtifact, TextureError> {
    TextureArtifact::from_tga(bytes, TextureSemantic::Color)
}

/// 3x2 image, rows listed in file order, pixels BGR.
fn bgr_3x2() -> Vec<u8> {
    vec![
        1, 2, 3, 4, 5, 6, 7, 8, 9, // file row 0: pixels A B C
        11, 12, 13, 14, 15, 16, 17, 18, 19, // file row 1: pixels D E F
    ]
}

fn rgba_row(pixels: &[[u8; 3]]) -> Vec<u8> {
    pixels
        .iter()
        .flat_map(|rgb| [rgb[0], rgb[1], rgb[2], 255])
        .collect()
}

const A: [u8; 3] = [3, 2, 1];
const B: [u8; 3] = [6, 5, 4];
const C: [u8; 3] = [9, 8, 7];
const D: [u8; 3] = [13, 12, 11];
const E: [u8; 3] = [16, 15, 14];
const F: [u8; 3] = [19, 18, 17];

#[test]
fn uncompressed_24_bit_bottom_left_origin_flips_rows() {
    let artifact = decode(&tga(2, 3, 2, 24, 0x00, &bgr_3x2())).unwrap();
    assert_eq!(artifact.payload, rgba_row(&[D, E, F, A, B, C]));
    assert_eq!(artifact.descriptor.width, 3);
    assert_eq!(artifact.descriptor.height, 2);
}

#[test]
fn uncompressed_24_bit_top_left_origin_keeps_row_order() {
    let artifact = decode(&tga(2, 3, 2, 24, 0x20, &bgr_3x2())).unwrap();
    assert_eq!(artifact.payload, rgba_row(&[A, B, C, D, E, F]));
}

#[test]
fn right_to_left_bit_mirrors_each_row() {
    let artifact = decode(&tga(2, 3, 2, 24, 0x30, &bgr_3x2())).unwrap();
    assert_eq!(artifact.payload, rgba_row(&[C, B, A, F, E, D]));
    let artifact = decode(&tga(2, 3, 2, 24, 0x10, &bgr_3x2())).unwrap();
    assert_eq!(artifact.payload, rgba_row(&[F, E, D, C, B, A]));
}

#[test]
fn uncompressed_32_bit_keeps_alpha_for_both_alpha_descriptor_values() {
    let data = [
        10, 20, 30, 40, 50, 60, 70, 80, 90, 100, 110, 120, 130, 140, 150, 160,
    ];
    let expected = vec![
        30, 20, 10, 40, 70, 60, 50, 80, // file row 0
        110, 100, 90, 120, 150, 140, 130, 160, // file row 1
    ];
    for descriptor in [0x20, 0x28] {
        let artifact = decode(&tga(2, 2, 2, 32, descriptor, &data)).unwrap();
        assert_eq!(artifact.payload, expected, "descriptor {descriptor:#x}");
    }
}

#[test]
fn image_id_and_footer_are_skipped() {
    let mut bytes = header(2, 2, 1, 24, 0x20);
    bytes[0] = 5;
    bytes.extend_from_slice(b"hello");
    bytes.extend_from_slice(&[1, 2, 3, 4, 5, 6]);
    bytes.extend_from_slice(&footer(0, 0));
    let artifact = decode(&bytes).unwrap();
    assert_eq!(artifact.payload, rgba_row(&[[3, 2, 1], [6, 5, 4]]));
}

#[test]
fn color_map_data_on_true_colour_image_is_skipped() {
    let mut bytes = header(2, 1, 1, 24, 0x20);
    bytes[1] = 1;
    bytes[5..7].copy_from_slice(&2_u16.to_le_bytes());
    bytes[7] = 24;
    bytes.extend_from_slice(&[9; 6]);
    bytes.extend_from_slice(&[1, 2, 3]);
    assert_eq!(decode(&bytes).unwrap().payload, vec![3, 2, 1, 255]);
}

#[test]
fn rle_24_bit_run_and_raw_packets() {
    // run of 2 (A), raw of 3 (B C D), run of 1 (E) = 6 pixels, 3x2
    let data = [
        0x81, 1, 2, 3, // run x2
        0x02, 4, 5, 6, 7, 8, 9, 11, 12, 13, // raw x3
        0x80, 14, 15, 16, // run x1
    ];
    let artifact = decode(&tga(10, 3, 2, 24, 0x20, &data)).unwrap();
    assert_eq!(artifact.payload, rgba_row(&[A, A, B, C, D, E]));
}

#[test]
fn rle_32_bit_packet_may_span_rows_and_flips_origin() {
    let data = [0x83, 1, 2, 3, 200, 0x01, 4, 5, 6, 7, 8, 9, 10, 11];
    let artifact = decode(&tga(10, 3, 2, 32, 0x00, &data)).unwrap();
    let a = [3, 2, 1, 200];
    let b = [6, 5, 4, 7];
    let c = [10, 9, 8, 11];
    // File order is a a a / a b c; the bottom-left origin puts the first file row last.
    let expected: Vec<u8> = [a, b, c, a, a, a].into_iter().flatten().collect();
    assert_eq!(artifact.payload, expected);
}

#[test]
fn greyscale_uncompressed_and_rle_expand_to_opaque_rgba() {
    let raw = decode(&tga(3, 3, 1, 8, 0x20, &[10, 20, 30])).unwrap();
    assert_eq!(
        raw.payload,
        vec![10, 10, 10, 255, 20, 20, 20, 255, 30, 30, 30, 255]
    );
    let rle = decode(&tga(11, 3, 1, 8, 0x20, &[0x81, 7, 0x00, 9])).unwrap();
    assert_eq!(rle.payload, vec![7, 7, 7, 255, 7, 7, 7, 255, 9, 9, 9, 255]);
}

#[test]
fn semantic_selects_srgb_or_linear_format() {
    let bytes = tga(2, 1, 1, 24, 0x20, &[1, 2, 3]);
    let color = TextureArtifact::from_tga(&bytes, TextureSemantic::Color).unwrap();
    assert_eq!(color.descriptor.format, TextureFormat::R8g8b8a8UnormSrgb);
    for semantic in [TextureSemantic::Normal, TextureSemantic::Data] {
        let other = TextureArtifact::from_tga(&bytes, semantic).unwrap();
        assert_eq!(other.descriptor.format, TextureFormat::R8g8b8a8Unorm);
        assert_eq!(other.descriptor.semantic, semantic);
    }
}

#[test]
fn decoded_artifact_round_trips_through_encode_and_decode() {
    for semantic in [TextureSemantic::Color, TextureSemantic::Data] {
        let artifact =
            TextureArtifact::from_tga(&tga(2, 3, 2, 24, 0x00, &bgr_3x2()), semantic).unwrap();
        assert_eq!(artifact.descriptor.mip_count, 1);
        assert_eq!(artifact.descriptor.array_layers, 1);
        assert_eq!(artifact.mips.len(), 1);
        assert_eq!(artifact.mips[0].payload_length, 24);
        let encoded = artifact.encode().unwrap();
        assert_eq!(TextureArtifact::decode(&encoded).unwrap(), artifact);
    }
}

#[test]
fn vignette_style_160x90_header_decodes_to_srgb_rgba() {
    let mut bytes = vec![
        0, 0, 2, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0xa0, 0, 0x5a, 0, 0x20, 0x20,
    ];
    bytes
        .extend((0..160 * 90).flat_map(|index: u32| [0, 0, 0, u8::try_from(index % 256).unwrap()]));
    let artifact = decode(&bytes).unwrap();
    assert_eq!(artifact.descriptor.width, 160);
    assert_eq!(artifact.descriptor.height, 90);
    assert_eq!(artifact.descriptor.format, TextureFormat::R8g8b8a8UnormSrgb);
    assert_eq!(artifact.payload.len(), 160 * 90 * 4);
    assert_eq!(artifact.payload[7], 1);
}

#[test]
fn extension_area_before_footer_is_accepted() {
    let mut bytes = tga(2, 1, 1, 24, 0x20, &[1, 2, 3]);
    let area_start = u32::try_from(bytes.len()).unwrap();
    bytes.extend_from_slice(&[0xaa; 495]);
    bytes.extend_from_slice(&footer(area_start, 0));
    assert_eq!(decode(&bytes).unwrap().payload, vec![3, 2, 1, 255]);
}

#[test]
fn rejects_color_mapped_images() {
    for image_type in [1, 9] {
        assert_eq!(
            decode(&tga(image_type, 1, 1, 8, 0, &[0])),
            Err(TextureError::TgaColorMapped(image_type))
        );
    }
}

#[test]
fn rejects_unsupported_image_types_and_color_map_types() {
    assert_eq!(
        decode(&tga(0, 1, 1, 24, 0, &[])),
        Err(TextureError::TgaUnsupportedImageType(0))
    );
    let mut bytes = tga(2, 1, 1, 24, 0, &[1, 2, 3]);
    bytes[1] = 2;
    assert_eq!(decode(&bytes), Err(TextureError::TgaInvalidColorMapType(2)));
}

#[test]
fn rejects_unsupported_bits_per_pixel() {
    for (image_type, bits) in [
        (2, 16),
        (2, 15),
        (2, 8),
        (10, 16),
        (3, 16),
        (3, 24),
        (11, 32),
    ] {
        assert_eq!(
            decode(&tga(image_type, 1, 1, bits, 0, &[0; 4])),
            Err(TextureError::TgaUnsupportedBitsPerPixel {
                image_type,
                bits_per_pixel: bits
            })
        );
    }
}

#[test]
fn rejects_zero_dimensions() {
    assert_eq!(
        decode(&tga(2, 0, 1, 24, 0, &[])),
        Err(TextureError::TgaZeroDimensions)
    );
    assert_eq!(
        decode(&tga(2, 1, 0, 24, 0, &[])),
        Err(TextureError::TgaZeroDimensions)
    );
}

#[test]
fn rejects_truncated_header_and_id() {
    assert_eq!(decode(&[]), Err(TextureError::TgaTruncatedHeader));
    assert_eq!(
        decode(&header(2, 1, 1, 24, 0)[..17]),
        Err(TextureError::TgaTruncatedHeader)
    );
    let mut bytes = header(2, 1, 1, 24, 0);
    bytes[0] = 4;
    bytes.extend_from_slice(b"ab");
    assert_eq!(decode(&bytes), Err(TextureError::TgaTruncatedHeader));
}

#[test]
fn rejects_truncated_pixel_data() {
    assert_eq!(
        decode(&tga(2, 2, 1, 24, 0, &[1, 2, 3, 4, 5])),
        Err(TextureError::TgaTruncatedPixelData)
    );
    assert_eq!(
        decode(&tga(10, 2, 1, 24, 0, &[0x01, 1, 2, 3, 4, 5])),
        Err(TextureError::TgaTruncatedPixelData)
    );
    assert_eq!(
        decode(&tga(10, 2, 1, 24, 0, &[0x80, 1, 2, 3])),
        Err(TextureError::TgaTruncatedPixelData)
    );
}

#[test]
fn huge_header_with_tiny_body_fails_without_allocating_the_image() {
    for image_type in [2, 10] {
        assert_eq!(
            decode(&tga(image_type, u16::MAX, u16::MAX, 32, 0, &[0; 8])),
            Err(TextureError::TgaTruncatedPixelData)
        );
    }
}

#[test]
fn rejects_rle_packet_overrunning_the_image() {
    assert_eq!(
        decode(&tga(10, 2, 1, 24, 0, &[0x82, 1, 2, 3])),
        Err(TextureError::TgaRlePacketOverrun)
    );
    assert_eq!(
        decode(&tga(
            10,
            2,
            1,
            24,
            0,
            &[0x00, 1, 2, 3, 0x01, 4, 5, 6, 7, 8, 9]
        )),
        Err(TextureError::TgaRlePacketOverrun)
    );
}

#[test]
fn rejects_trailing_data_that_is_not_a_footer() {
    assert_eq!(
        decode(&tga(2, 1, 1, 24, 0, &[1, 2, 3, 4])),
        Err(TextureError::TgaTrailingData(1))
    );
    let mut garbage = tga(2, 1, 1, 24, 0, &[1, 2, 3]);
    garbage.extend_from_slice(&[0; 30]);
    assert_eq!(decode(&garbage), Err(TextureError::TgaTrailingData(30)));
    let mut rle = tga(10, 1, 1, 24, 0, &[0x00, 1, 2, 3, 0xff]);
    assert_eq!(decode(&rle), Err(TextureError::TgaTrailingData(1)));
    rle.truncate(rle.len() - 1);
    assert!(decode(&rle).is_ok());
}

#[test]
fn rejects_footer_with_untethered_gap_or_bad_offsets() {
    let mut gap = tga(2, 1, 1, 24, 0, &[1, 2, 3, 9, 9]);
    gap.extend_from_slice(&footer(0, 0));
    assert_eq!(decode(&gap), Err(TextureError::TgaTrailingData(2)));

    let mut outside = tga(2, 1, 1, 24, 0, &[1, 2, 3]);
    outside.extend_from_slice(&footer(7, 0));
    assert_eq!(decode(&outside), Err(TextureError::TgaInvalidFooter));
}
