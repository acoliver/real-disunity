//! The render queue of a decoded shader: the first sub-shader's queue tag, `Geometry` without one.

#[path = "support/shader_bytes/queue.rs"]
mod shader_bytes;

use shader_bytes::shader;
use worldrunner_unity_import::{player_shader_refs::shader_render_queue, player_shaders::VULKAN};
#[path = "support/player_file.rs"]
#[allow(dead_code)] // Other player integration tests use the remaining fixture helpers.
mod player_file;
use player_file::{object, write_file};
use worldrunner_unity_serialized::{ClassId, shader::Shader};

fn decoded(queue: Option<(&str, &str)>, passes: &[usize]) -> Shader {
    let data = shader("Test/Queue", queue, passes);
    let dir = tempfile::tempdir().unwrap();
    let types = [ClassId::SHADER];
    write_file(
        dir.path(),
        "level0",
        &types,
        None,
        vec![object(&types, 1, ClassId::SHADER, data)],
        &[],
    );
    let path = dir.path().join("level0");
    worldrunner_unity_import::player_objects::OpenFile::open(&path)
        .unwrap()
        .decode(1)
        .unwrap()
}

#[test]
fn a_named_queue_with_an_offset_is_its_number() {
    let shader = decoded(Some(("QUEUE", "Transparent-50")), &[1]);
    assert_eq!(shader_render_queue(&shader), Ok(2950));
}

#[test]
fn a_shader_without_a_queue_tag_is_in_the_geometry_queue() {
    assert_eq!(shader_render_queue(&decoded(None, &[1])), Ok(2000));
}

#[test]
fn a_shader_without_sub_shaders_is_in_the_geometry_queue() {
    assert_eq!(shader_render_queue(&decoded(None, &[])), Ok(2000));
}

#[test]
fn a_queue_the_engine_cannot_read_is_named() {
    let shader = decoded(Some(("QUEUE", "Sometime")), &[1]);
    assert!(
        shader_render_queue(&shader)
            .unwrap_err()
            .contains("Sometime")
    );
}

#[test]
fn the_vulkan_platform_is_unitys_number_18() {
    assert_eq!(VULKAN, 18);
}
