#[path = "support/decode.rs"]
mod decode;
mod support;

use decode::decode_one;
use worldrunner_unity_serialized::{
    ClassId, SerializedError, graphics_settings::GraphicsSettings, object::PPtr,
    write::ObjectWriter,
};

const fn external(path_id: i64) -> PPtr {
    PPtr {
        file_id: 1,
        path_id,
    }
}

const NONE: PPtr = PPtr {
    file_id: 0,
    path_id: 0,
};

/// The graphics APIs of the Linux and the Mac Old World player.
const LINUX_APIS: &[i32] = &[15, 18];
const MAC_APIS: &[i32] = &[14];

/// A `GraphicsSettings` as the Old World players store it, with one settings entry for each of
/// `apis`. The fields the decoder skips hold a marker, so a wrong skip length misreads the
/// references after them.
fn graphics_bytes(
    big_endian: bool,
    shaders: i64,
    apis: &[i32],
    [pipeline, global_settings]: [PPtr; 2],
) -> Vec<u8> {
    let mut w = ObjectWriter::new(big_endian);
    for mode in 0..7 {
        w.i32(mode).pptr(external(10 + i64::from(mode)));
    }
    w.i32(2);
    w.pptrs(&included(shaders)).unwrap();
    w.pptrs(&[]).unwrap();
    w.i32(-1);
    w.pptr(external(2));
    w.pptr(pipeline);
    w.i32(0).floats(&[0.0, 0.0, 1.0]).i32(1).i32(1);
    w.bytes(&[0xAB; 40]);
    w.i32(i32::try_from(apis.len()).unwrap());
    for &api in apis {
        w.i32(api);
        for _ in 0..3 {
            w.i32(2).bytes(&[0xAB; 8]);
        }
    }
    w.bytes(&[0xAB; 8]);
    w.pptr(global_settings);
    w.bytes(&[0; 12]);
    w.finish()
}

fn included(shaders: i64) -> Vec<PPtr> {
    (0..shaders).map(|i| external(100 + i)).collect()
}

fn decode_graphics(bytes: Vec<u8>, big_endian: bool) -> Result<GraphicsSettings, SerializedError> {
    decode_one(ClassId::GRAPHICS_SETTINGS, bytes, big_endian)
}

#[test]
fn decodes_the_references_for_any_number_of_graphics_apis() {
    // The first two sizes are those of the Linux and the Mac Old World player's objects.
    for (shaders, apis, size) in [(48, LINUX_APIS, 908), (49, MAC_APIS, 880), (48, &[], 828)] {
        for big_endian in [false, true] {
            let references = [external(4988), external(4990)];
            let bytes = graphics_bytes(big_endian, shaders, apis, references);
            assert_eq!(bytes.len(), size, "{apis:?}");
            assert_eq!(
                decode_graphics(bytes, big_endian).unwrap(),
                GraphicsSettings {
                    always_included_shaders: included(shaders),
                    render_pipeline: external(4988),
                    global_settings: external(4990),
                },
                "{apis:?}"
            );
        }
    }
}

#[test]
fn a_player_without_a_pipeline_has_null_references() {
    let settings =
        decode_graphics(graphics_bytes(false, 48, LINUX_APIS, [NONE, NONE]), false).unwrap();
    assert!(settings.render_pipeline.is_null());
    assert!(settings.global_settings.is_null());
}

#[test]
fn the_pipeline_and_the_global_settings_are_told_apart() {
    let settings = decode_graphics(
        graphics_bytes(false, 48, LINUX_APIS, [external(1), NONE]),
        false,
    )
    .unwrap();
    assert_eq!(settings.render_pipeline, external(1));
    assert!(settings.global_settings.is_null());
    let settings = decode_graphics(
        graphics_bytes(false, 48, LINUX_APIS, [NONE, external(2)]),
        false,
    )
    .unwrap();
    assert!(settings.render_pipeline.is_null());
    assert_eq!(settings.global_settings, external(2));
}

#[test]
fn rejects_graphics_api_counts_that_do_not_fit() {
    let bytes = graphics_bytes(false, 48, LINUX_APIS, [external(4988), external(4990)]);
    // The number of APIs, then the length of the first API's first list.
    for offset in [792, 800] {
        assert_eq!(bytes[offset..offset + 4], 2_i32.to_le_bytes());
        for count in [-1, i32::MAX] {
            let mut bad = bytes.clone();
            bad[offset..offset + 4].copy_from_slice(&count.to_le_bytes());
            let error = decode_graphics(bad, false).unwrap_err();
            assert!(
                matches!(error, SerializedError::InvalidCount { count: found, .. } if found == count),
                "count {count} at {offset}: {error}"
            );
        }
    }
}

#[test]
fn the_object_must_be_filled_exactly() {
    let bytes = graphics_bytes(false, 48, LINUX_APIS, [external(4988), external(4990)]);
    for end in 0..bytes.len() {
        let error = decode_graphics(bytes[..end].to_vec(), false).unwrap_err();
        assert!(
            matches!(
                error,
                SerializedError::Truncated { .. } | SerializedError::InvalidCount { .. }
            ),
            "prefix {end}: {error}"
        );
    }
    let mut longer = bytes;
    longer.push(0);
    assert!(decode_graphics(longer, false).is_err());
}
