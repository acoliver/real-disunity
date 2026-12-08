use super::{hardening::textured_quad, *};

#[test]
fn png_accepts_zero_alignment_padding_after_iend() {
    let png = png_fixture();
    let clean = load_glb(&textured_quad("image/png", &png), GltfOptions::default()).unwrap();
    for tail in [&[0][..], &[0, 0, 0]] {
        let encoded = [png.as_slice(), tail].concat();
        let asset = load_glb(
            &textured_quad("image/png", &encoded),
            GltfOptions::default(),
        )
        .unwrap();
        assert_eq!(asset.textures(), clean.textures());
    }
    for tail in [&[1][..], &[0, 0, 0, 0]] {
        let encoded = [png.as_slice(), tail].concat();
        assert!(matches!(
            load_glb(
                &textured_quad("image/png", &encoded),
                GltfOptions::default()
            ),
            Err(GltfError::Image { index: 0, .. })
        ));
    }
}

#[test]
fn png_exif_does_not_count_against_pixel_scratch() {
    let mut png = png_fixture();
    let mut exif = vec![0; 2 * 1024 * 1024];
    exif[..8].copy_from_slice(b"II\x2a\0\x08\0\0\0");
    let mut encoded = Vec::new();
    let mut writer = png::Encoder::new(&mut encoded, 2, 2)
        .write_header()
        .unwrap();
    writer.write_chunk(png::chunk::eXIf, &exif).unwrap();
    writer.write_image_data(&[0; 4]).unwrap();
    writer.finish().unwrap();
    let end = 33 + 12 + exif.len();
    png.splice(33..33, encoded[33..end].iter().copied());
    let options = GltfOptions {
        limits: GltfLimits {
            max_image_scratch_bytes: 528 * 1024,
            ..GltfLimits::default()
        },
        ..GltfOptions::default()
    };
    let clean = load_glb(&textured_quad("image/png", &png_fixture()), options).unwrap();
    let with_exif = load_glb(&textured_quad("image/png", &png), options).unwrap();
    assert_eq!(with_exif.textures(), clean.textures());
}

#[test]
fn wide_single_mcu_row_jpeg_has_a_checked_scratch_boundary() {
    let jpeg = include_bytes!("../test-wide.jpg");
    // 8192x8 grayscale: output, padded samples, two live i16 rows, and a whole queued row.
    let bound = 8 * 8192 * 8 + 4 * jpeg.len() + 128 * 1024 + 128;
    let bytes = textured_quad("image/jpeg", jpeg);
    let load = |max_image_scratch_bytes| {
        load_glb(
            &bytes,
            GltfOptions {
                limits: GltfLimits {
                    max_image_scratch_bytes,
                    ..GltfLimits::default()
                },
                ..GltfOptions::default()
            },
        )
    };
    assert!(matches!(
        load(bound - 1),
        Err(GltfError::Limit {
            resource: "image scratch bytes",
            ..
        })
    ));
    assert!(load(bound + 1).is_ok());
}

#[test]
fn jpeg_rejects_either_dimension_beyond_decoder_row_bound() {
    for (width, height) in [(1_u16, 65_529_u16), (65_529, 1)] {
        let mut jpeg = vec![0xff, 0xd8, 0xff, 0xc0, 0, 11, 8];
        jpeg.extend_from_slice(&height.to_be_bytes());
        jpeg.extend_from_slice(&width.to_be_bytes());
        jpeg.extend_from_slice(&[1, 1, 0x11, 0]);
        assert!(matches!(
            load_glb(&textured_quad("image/jpeg", &jpeg), GltfOptions::default()),
            Err(GltfError::Image { index: 0, reason }) if reason.contains("65528")
        ));
    }
}

#[test]
fn jpeg_decoder_fills_unwritten_scan_blocks_after_early_end_marker() {
    let jpeg = include_bytes!("../test-gray.jpg");
    let marker = |kind| {
        jpeg.windows(2)
            .position(|pair| pair == [0xff, kind])
            .unwrap()
    };
    let sof = marker(0xc0);
    let sos = marker(0xda);
    let scan = sos
        + 2
        + usize::from(u16::from_be_bytes(
            jpeg[sos + 2..sos + 4].try_into().unwrap(),
        ));
    let mut truncated = jpeg[..scan].to_vec();
    truncated[sof + 7..sof + 9].copy_from_slice(&16_u16.to_be_bytes());
    truncated.extend([0xff, 0xd9]);

    let asset = load_glb(
        &textured_quad("image/jpeg", &truncated),
        GltfOptions::default(),
    )
    .unwrap();
    let texture = asset.materials()[0].normal.unwrap().texture.raw() as usize;
    let crate::SceneTexture::Texels {
        width,
        height,
        bytes,
        ..
    } = &asset.textures()[texture]
    else {
        panic!("expected decoded texels");
    };
    assert_eq!((*width, *height), (16, 2));
    assert_eq!(&bytes[..16 * 2 * 4], [128, 128, 128, 255].repeat(16 * 2));
}
