//! Loading a shader from a synthetic player data directory.

use std::collections::BTreeMap;
use std::path::Path;
use wgpu::naga::{self, Binding, ShaderStage};

use crate::PlayError;
use crate::player::{PlayerLaunch, prepare_player};
use worldrunner_render_program::unity::{module::StageParameters, shader::PassSelector};
use worldrunner_unity_serialized::{
    object::{Layout, ObjectReader},
    shader::Shader,
    shader_parameters::ResourceKind,
    write::ObjectData,
};
use worldrunner_world_simulation::graphics::ShaderSource;

use super::super::shaders::{ShaderLoadError, ShaderLoader};
use crate::shader_fixture::{COMBINER_ID, MRT_ID, SHADER_FILE, executable_objects, write_objects};

#[path = "../../../../unity-import/tests/support/shader_bytes/variants.rs"]
mod shader_bytes;

/// `ShaderCompilerPlatform` of Vulkan, and of another platform.
const VULKAN: u32 = 18;
const OTHER: u32 = 14;

/// A shader object to write: its path id, platforms, passes and queue tag.
struct Spec<'a> {
    path_id: i64,
    platforms: &'a [u32],
    passes: usize,
    queue: Option<(&'a str, &'a str)>,
}

fn spec(path_id: i64, platforms: &[u32], passes: usize) -> Spec<'_> {
    Spec {
        path_id,
        platforms,
        passes,
        queue: None,
    }
}

fn write(directory: &Path, file: &str, shaders: &[Spec<'_>]) {
    let objects = shaders
        .iter()
        .map(|shader| ObjectData {
            path_id: shader.path_id,
            type_index: 0,
            data: shader_bytes::shader_with_platforms(
                "Test/Shader",
                shader.queue,
                &[shader.passes],
                shader.platforms,
            ),
        })
        .collect();
    write_objects(directory, file, objects);
}

fn fragment_output_locations(
    stage: &worldrunner_render_program::unity::module::StageProgram,
) -> Vec<u32> {
    let module = stage.naga_module();
    let entry = module
        .entry_points
        .iter()
        .find(|entry| entry.stage == ShaderStage::Fragment)
        .unwrap();
    let result = entry.function.result.as_ref().unwrap();
    match &result.binding {
        Some(Binding::Location { location, .. }) => vec![*location],
        Some(_) => Vec::new(),
        None => match &module.types[result.ty].inner {
            naga::TypeInner::Struct { members, .. } => members
                .iter()
                .filter_map(|member| match member.binding.as_ref() {
                    Some(Binding::Location { location, .. }) => Some(*location),
                    _ => None,
                })
                .collect(),
            _ => Vec::new(),
        },
    }
}

fn source(file: &str, path_id: i64) -> ShaderSource {
    ShaderSource {
        file: file.to_owned(),
        path_id,
    }
}

#[test]
fn a_shader_loads_from_the_file_and_object_its_source_names() {
    let directory = tempfile::tempdir().unwrap();
    write(
        directory.path(),
        "level0",
        &[
            spec(3, &[OTHER, VULKAN], 2),
            Spec {
                queue: Some(("QUEUE", "Transparent")),
                ..spec(4, &[VULKAN], 5)
            },
        ],
    );
    let mut loader = ShaderLoader::new(directory.path());
    let first = loader.load(&source("level0", 3)).unwrap();
    assert_eq!(first.passes, 2);
    assert_eq!(first.queue, 2000, "no queue tag is the geometry queue");
    let second = loader.load(&source("level0", 4)).unwrap();
    assert_eq!((second.passes, second.queue), (5, 3000));
}

#[test]
fn a_file_in_a_subdirectory_is_named_with_forward_slashes() {
    let directory = tempfile::tempdir().unwrap();
    write(
        directory.path(),
        "Resources/shaders.assets",
        &[spec(1, &[VULKAN], 1)],
    );
    let mut loader = ShaderLoader::new(directory.path());
    assert_eq!(
        loader
            .load(&source("Resources/shaders.assets", 1))
            .unwrap()
            .passes,
        1
    );
}

#[test]
fn a_source_is_decoded_once_however_many_shaders_name_it() {
    let directory = tempfile::tempdir().unwrap();
    write(directory.path(), "level0", &[spec(3, &[VULKAN], 2)]);
    let mut loader = ShaderLoader::new(directory.path());
    let wanted = source("level0", 3);
    loader.load(&wanted).unwrap();
    // The file is gone, so a second decode would fail; the cached one serves.
    std::fs::remove_file(directory.path().join("level0")).unwrap();
    assert_eq!(loader.load(&wanted).unwrap().passes, 2);
    assert_eq!(loader.sources(), 1);
}

#[test]
fn a_source_that_failed_is_not_read_again() {
    let directory = tempfile::tempdir().unwrap();
    let mut loader = ShaderLoader::new(directory.path());
    let wanted = source("missing", 1);
    assert!(matches!(
        loader.load(&wanted),
        Err(ShaderLoadError::Read(_))
    ));
    write(directory.path(), "missing", &[spec(1, &[VULKAN], 1)]);
    assert!(
        matches!(loader.load(&wanted), Err(ShaderLoadError::Read(_))),
        "the failure is kept"
    );
    assert_eq!(loader.sources(), 1);
}

#[test]
fn a_shader_with_no_vulkan_platform_is_named() {
    let directory = tempfile::tempdir().unwrap();
    write(directory.path(), "level0", &[spec(1, &[OTHER], 1)]);
    let mut loader = ShaderLoader::new(directory.path());
    let error = loader.load(&source("level0", 1)).err().unwrap();
    assert!(matches!(error, ShaderLoadError::NoVulkanPlatform));
    assert_eq!(error.name(), "NoVulkanPlatform");
}

#[test]
fn prepare_player_rejects_non_vulkan_shaders_before_building_tools() {
    let directory = tempfile::tempdir().unwrap();
    write(directory.path(), "level0", &[spec(1, &[OTHER], 1)]);

    let result = prepare_player(directory.path(), "level0", PlayerLaunch::default());

    assert!(
        matches!(
            result,
            Err(PlayError::Player(
                worldrunner_unity_import::PlayerError::NoSpirvPrograms { shaders: 1 }
            ))
        ),
        "{:?}",
        result.err()
    );
}

#[test]
fn a_path_that_leaves_the_data_directory_is_refused_before_it_is_opened() {
    let directory = tempfile::tempdir().unwrap();
    let mut loader = ShaderLoader::new(directory.path().join("data"));
    for file in ["../level0", "/etc/passwd", "a/../../b", "..", "a\\b", ""] {
        assert!(
            matches!(
                loader.load(&source(file, 1)),
                Err(ShaderLoadError::OutsideDataDirectory { .. })
            ),
            "{file:?}"
        );
    }
}

#[test]
fn exact_shader_ids_load_executable_stages_across_object_refusals() {
    let directory = tempfile::tempdir().unwrap();
    let [three_outputs, combining] = executable_objects();
    let mut malformed = ObjectData {
        path_id: 7103,
        type_index: three_outputs.type_index,
        data: three_outputs.data.clone(),
    };

    let mut reader = ObjectReader::new(&malformed.data, false);
    let decoded = Shader::read(&mut reader).unwrap();
    let blob = decoded.compiled.blob;
    let offset = usize::try_from(decoded.compiled.offsets[0][0]).unwrap();
    let length = usize::try_from(decoded.compiled.compressed_lengths[0][0]).unwrap();
    let chunk = blob.start + offset..blob.start + offset + length;
    // Zero token and zero match offset force a decompression failure without changing any range.
    assert!(length >= 3);
    malformed.data[chunk.start..chunk.start + 3].fill(0);

    write_objects(
        directory.path(),
        SHADER_FILE,
        vec![three_outputs, combining, malformed],
    );
    let mut loader = ShaderLoader::new(directory.path());
    for path_id in [MRT_ID, COMBINER_ID] {
        assert_eq!(
            loader.load(&source(SHADER_FILE, path_id)).unwrap().passes,
            1
        );
    }
    assert!(matches!(
        loader.load(&source(SHADER_FILE, 7103)),
        Err(ShaderLoadError::Read(reason)) if reason.contains("shader platform 0, chunk 0 does not decompress:")
    ));
    assert!(matches!(
        loader.load(&source(SHADER_FILE, 7199)),
        Err(ShaderLoadError::Read(reason)) if reason.ends_with("no object with path ID 7199")
    ));
    let mut three = loader.load(&source(SHADER_FILE, MRT_ID)).unwrap();
    let mut combine = loader.load(&source(SHADER_FILE, COMBINER_ID)).unwrap();
    assert_eq!(
        loader.sources(),
        4,
        "each exact file and object ID has one cache entry"
    );

    let selector = PassSelector::Tag {
        key: "LIGHTMODE".into(),
        values: vec!["Alpha".into()],
    };
    let three = three.program.resolve(&selector, &[]).unwrap();
    assert!(!three.variant.vertex.module().words.is_empty());
    assert!(!three.variant.fragment.module().words.is_empty());
    assert_eq!(three.variant.channels.channels, vec![[0, 0], [4, 1]]);
    assert_eq!(
        fragment_output_locations(&three.variant.fragment),
        vec![0, 1, 2]
    );

    let combine = combine.program.resolve(&selector, &[]).unwrap();
    assert!(!combine.variant.vertex.module().words.is_empty());
    assert!(!combine.variant.fragment.module().words.is_empty());
    assert_eq!(combine.variant.channels.channels, vec![[0, 0], [4, 1]]);
    assert_eq!(
        fragment_output_locations(&combine.variant.fragment),
        vec![0]
    );
    let StageParameters::Variant(parameters) = combine.variant.fragment.parameters() else {
        panic!("camera shader stores variant-wide parameters");
    };
    let mut texture_slots: Vec<_> = parameters
        .bindings
        .iter()
        .filter_map(|binding| match &binding.kind {
            ResourceKind::Texture {
                sampler: Some(sampler),
                ..
            } => Some((
                binding.name.as_str(),
                binding.slot.set,
                binding.slot.binding,
                sampler.set,
                sampler.binding,
            )),
            _ => None,
        })
        .collect();
    texture_slots.sort_unstable();
    assert_eq!(
        texture_slots,
        vec![("_First", 0, 2, 0, 3), ("_Second", 0, 4, 0, 5)]
    );
}

#[test]
fn the_census_counts_shaders_programs_passes_and_failures_by_name() {
    use super::super::census::shader_census;
    let directory = tempfile::tempdir().unwrap();
    write(
        directory.path(),
        "level0",
        &[spec(1, &[VULKAN], 2), spec(2, &[OTHER], 1)],
    );
    write(
        directory.path(),
        "sharedassets0.assets",
        &[spec(5, &[VULKAN], 3)],
    );
    // A file that is not a serialized file of the player is not read.
    std::fs::write(directory.path().join("boot.config"), b"not serialized").unwrap();
    let census = shader_census(directory.path()).unwrap();
    assert_eq!((census.shaders, census.loaded, census.passes), (3, 2, 5));
    assert_eq!(census.failed.get("NoVulkanPlatform"), Some(&1));
    assert_eq!(census.failed.len(), 1);
    // The synthetic passes carry no tags at all.
    assert_eq!(
        census.light_modes,
        BTreeMap::from([("(none)".to_owned(), 5)])
    );
    assert_eq!(census.shaders_without_light_mode, 2);
}
