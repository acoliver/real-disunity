//! A player whose shaders have no Vulkan platform fails by name where its Vulkan shaders are
//! collected, rather than yielding nothing; a player with any Vulkan shader skips the others.

use std::path::{Path, PathBuf};

#[path = "support/shader_bytes/variants.rs"]
mod shader_bytes;

use shader_bytes::shader_with_platforms;
use worldrunner_unity_import::{
    PlayerError,
    player_parameters::parameter_report,
    player_shaders::{require_vulkan_shader, shader_report},
    player_variants::{Event, walk_variants},
};
#[path = "support/player_file.rs"]
#[allow(dead_code)] // Other player integration tests use the remaining fixture helpers.
mod player_file;
use player_file::{object, write_file};
use worldrunner_unity_serialized::ClassId;

/// `ShaderCompilerPlatform` of Vulkan.
const VULKAN: u32 = 18;
/// A platform other than Vulkan, with the value Metal has.
const OTHER: u32 = 14;

fn shader_object(
    types: &[ClassId],
    path_id: i64,
    platforms: &[u32],
) -> worldrunner_unity_serialized::write::ObjectData {
    object(
        types,
        path_id,
        ClassId::SHADER,
        shader_with_platforms("Test/Shader", None, &[1], platforms),
    )
}

/// A serialized file holding one shader for each platform list.
fn write_player(dir: &Path, shaders: &[&[u32]]) -> Vec<PathBuf> {
    let types = [ClassId::SHADER];
    let objects = shaders
        .iter()
        .zip(1..)
        .map(|(platforms, path_id)| shader_object(&types, path_id, platforms))
        .collect();
    write_file(dir, "level0", &types, None, objects, &[]);
    vec![dir.join("level0")]
}

fn walked_shaders(paths: &[PathBuf]) -> Result<usize, PlayerError> {
    let mut shaders = 0;
    walk_variants(paths, &mut |event| {
        if matches!(event, Event::Shader(_)) {
            shaders += 1;
        }
    })?;
    Ok(shaders)
}

#[test]
fn walk_names_a_player_whose_shaders_have_no_vulkan_platform() {
    let dir = tempfile::tempdir().unwrap();
    let paths = write_player(dir.path(), &[&[OTHER]]);
    let error = walked_shaders(&paths).unwrap_err();
    assert!(matches!(error, PlayerError::NoSpirvPrograms { shaders: 1 }));
    assert_eq!(
        error.to_string(),
        "no SPIR-V programs; Metal programs unsupported: none of the player's 1 shaders has a \
         Vulkan platform"
    );
}

#[test]
fn walk_counts_every_shader_of_a_player_without_vulkan() {
    let dir = tempfile::tempdir().unwrap();
    let paths = write_player(dir.path(), &[&[OTHER], &[], &[OTHER, 4]]);
    assert!(matches!(
        walked_shaders(&paths),
        Err(PlayerError::NoSpirvPrograms { shaders: 3 })
    ));
}

#[test]
fn walk_skips_shaders_without_vulkan_beside_one_with_it() {
    let dir = tempfile::tempdir().unwrap();
    let paths = write_player(dir.path(), &[&[OTHER], &[OTHER, VULKAN]]);
    assert_eq!(walked_shaders(&paths).unwrap(), 1);
}

#[test]
fn walk_finds_no_error_in_a_player_without_shaders() {
    let dir = tempfile::tempdir().unwrap();
    let paths = write_player(dir.path(), &[]);
    assert_eq!(walked_shaders(&paths).unwrap(), 0);
}

#[test]
fn the_vulkan_requirement_counts_non_vulkan_shaders_across_files() {
    let dir = tempfile::tempdir().unwrap();
    let types = [ClassId::SHADER];
    let first = dir.path().join("level0");
    let second = dir.path().join("sharedassets0.assets");
    write_file(
        dir.path(),
        "level0",
        &types,
        None,
        vec![shader_object(&types, 1, &[OTHER])],
        &[],
    );
    write_file(
        dir.path(),
        "sharedassets0.assets",
        &types,
        None,
        vec![shader_object(&types, 2, &[])],
        &[],
    );

    assert!(matches!(
        require_vulkan_shader(&[first, second]),
        Err(PlayerError::NoSpirvPrograms { shaders: 2 })
    ));
}

#[test]
fn the_vulkan_requirement_accepts_a_vulkan_shader_among_others() {
    let dir = tempfile::tempdir().unwrap();
    let paths = write_player(dir.path(), &[&[OTHER], &[VULKAN]]);
    assert!(require_vulkan_shader(&paths).is_ok());
}

#[test]
fn the_vulkan_requirement_accepts_a_player_without_shaders() {
    let dir = tempfile::tempdir().unwrap();
    let paths = write_player(dir.path(), &[]);
    assert!(require_vulkan_shader(&paths).is_ok());
}

#[test]
fn the_vulkan_requirement_stops_after_the_first_vulkan_shader() {
    let dir = tempfile::tempdir().unwrap();
    let paths = write_player(dir.path(), &[&[VULKAN]]);
    let paths = [paths[0].clone(), dir.path().join("missing-after-vulkan")];
    assert!(require_vulkan_shader(&paths).is_ok());
}

#[test]
fn the_shader_report_names_a_player_without_vulkan() {
    let dir = tempfile::tempdir().unwrap();
    let paths = write_player(dir.path(), &[&[OTHER]]);
    assert!(matches!(
        shader_report(&paths),
        Err(PlayerError::NoSpirvPrograms { shaders: 1 })
    ));
}

#[test]
fn the_shader_report_counts_the_vulkan_shaders_beside_others() {
    let dir = tempfile::tempdir().unwrap();
    let paths = write_player(dir.path(), &[&[OTHER], &[VULKAN]]);
    assert_eq!(shader_report(&paths).unwrap().shaders, 1);
    let paths = write_player(dir.path(), &[]);
    assert_eq!(shader_report(&paths).unwrap().shaders, 0);
}

#[test]
fn the_parameter_report_names_a_player_without_vulkan() {
    let dir = tempfile::tempdir().unwrap();
    let paths = write_player(dir.path(), &[&[OTHER]]);
    assert!(matches!(
        parameter_report(&paths),
        Err(PlayerError::NoSpirvPrograms { shaders: 1 })
    ));
}

#[test]
fn the_parameter_report_counts_the_vulkan_shaders_beside_others() {
    let dir = tempfile::tempdir().unwrap();
    let paths = write_player(dir.path(), &[&[OTHER], &[VULKAN]]);
    assert_eq!(parameter_report(&paths).unwrap().shaders, 1);
    let paths = write_player(dir.path(), &[]);
    assert_eq!(parameter_report(&paths).unwrap().shaders, 0);
}
