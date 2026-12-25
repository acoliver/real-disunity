use std::sync::Arc;

use wgpu::{SamplerBindingType, ShaderStages, TextureSampleType, TextureViewDimension};
use worldrunner_render_program::binding::{
    BindingAddress, BindingSource, EngineSemantic, PropertyId, ResourceKind, ResourceLayout,
};
use worldrunner_render_program::constants::{BoundConstantLayout, ConstantLayout};
use worldrunner_render_program::layout::{LayoutError, ProgramLayout};
use worldrunner_render_program::module::{
    ModuleError, StageDeclarations, StageKind, StageModule, StageProgram, StageSource,
};
use worldrunner_render_program::unity::synthetic::stage_spirv;

const BOTH: &str = "
struct Params { value: vec4<f32> }
@group(0) @binding(0) var<uniform> params: Params;
@group(1) @binding(3) var image: texture_2d<f32>;
@vertex fn vs() -> @builtin(position) vec4<f32> { return params.value; }
@fragment fn fs() -> @location(0) vec4<f32> { return textureLoad(image, vec2<i32>(0), 0) + params.value; }";

fn stage(source: &str, entry: &str, kind: StageKind) -> StageProgram {
    StageProgram::new(
        StageModule {
            source: StageSource::Wgsl(Arc::from(source)),
            entry_point: entry.into(),
            kind,
        },
        StageDeclarations::default(),
    )
    .unwrap()
}

fn stages() -> [StageProgram; 2] {
    [
        stage(BOTH, "vs", StageKind::Vertex),
        stage(BOTH, "fs", StageKind::Fragment),
    ]
}

/// Classifies every resource as unnamed and keeps its reflected kind.
fn unnamed() -> impl FnMut(&str, ResourceKind) -> Result<(BindingSource, ResourceKind), String> {
    |_, kind| Ok((BindingSource::Unnamed, kind))
}

fn binding(
    layout: &ResourceLayout,
    set: u32,
    binding: u32,
) -> &worldrunner_render_program::binding::ResourceBinding {
    layout.find(BindingAddress { set, binding }).unwrap()
}

#[test]
fn shared_resources_have_exact_stage_visibility() {
    let stage = stages();
    let layout = ResourceLayout::from_stages(&[&stage[0], &stage[1]], unnamed()).unwrap();
    assert_eq!(
        binding(&layout, 0, 0).visibility,
        ShaderStages::VERTEX | ShaderStages::FRAGMENT
    );
    assert_eq!(binding(&layout, 1, 3).visibility, ShaderStages::FRAGMENT);
}

#[test]
fn shared_uniform_uses_largest_reflected_size() {
    let vertex = stage(
        "@group(0) @binding(0) var<uniform> params: vec4<f32>; @vertex fn vs() -> @builtin(position) vec4<f32> { return params; }",
        "vs",
        StageKind::Vertex,
    );
    let fragment = stage(
        "struct Params { a: vec4<f32>, b: vec4<f32> } @group(0) @binding(0) var<uniform> params: Params; @fragment fn fs() -> @location(0) vec4<f32> { return params.a + params.b; }",
        "fs",
        StageKind::Fragment,
    );
    let layout = ResourceLayout::from_stages(&[&vertex, &fragment], unnamed()).unwrap();
    assert_eq!(binding(&layout, 0, 0).kind.min_size(), 32);
}

#[test]
fn a_declared_buffer_size_raises_the_reflected_minimum_and_never_lowers_it() {
    let s = stages();
    for (asked, kept) in [(64, 64), (4, 16)] {
        let layout = ResourceLayout::from_stages(&[&s[0]], |_, _| {
            Ok((
                BindingSource::Unnamed,
                ResourceKind::Uniform { min_size: asked },
            ))
        })
        .unwrap();
        assert_eq!(binding(&layout, 0, 0).kind.min_size(), kept);
    }
}

#[test]
fn reflected_entries_are_ordered_by_set_and_binding() {
    let source = "@group(2) @binding(1) var<uniform> a: vec4<f32>; @group(0) @binding(9) var<uniform> b: vec4<f32>; @group(0) @binding(2) var<uniform> c: vec4<f32>; @compute @workgroup_size(1) fn run() { let x = a + b + c; }";
    let s = stage(source, "run", StageKind::Compute);
    let layout = ResourceLayout::from_stages(&[&s], unnamed()).unwrap();
    assert_eq!(
        layout
            .bindings
            .iter()
            .map(|b| (b.at.set, b.at.binding))
            .collect::<Vec<_>>(),
        [(0, 2), (0, 9), (2, 1)]
    );
}

#[test]
fn storage_image_and_buffer_keep_reflected_details() {
    let source = "@group(0) @binding(0) var<storage, read_write> data: array<u32>; @group(0) @binding(1) var image: texture_storage_2d<rgba8unorm, write>; @compute @workgroup_size(1) fn run() { data[0] = 1u; textureStore(image, vec2<i32>(0), vec4<f32>(1.0)); }";
    let s = stage(source, "run", StageKind::Compute);
    let layout = ResourceLayout::from_stages(&[&s], unnamed()).unwrap();
    assert!(matches!(
        binding(&layout, 0, 0).kind,
        ResourceKind::Storage {
            access: worldrunner_render_program::binding::StorageAccess::ReadWrite,
            ..
        }
    ));
    assert!(matches!(
        binding(&layout, 0, 1).kind,
        ResourceKind::StorageImage {
            access: wgpu::StorageTextureAccess::WriteOnly,
            format: wgpu::TextureFormat::Rgba8Unorm,
            ..
        }
    ));
    assert_eq!(binding(&layout, 0, 1).visibility, ShaderStages::COMPUTE);
}

#[test]
fn declaration_keeps_property_engine_and_unnamed_sources() {
    let source = "@group(0) @binding(0) var<uniform> a: vec4<f32>; @group(0) @binding(1) var<uniform> b: vec4<f32>; @group(0) @binding(2) var<uniform> c: vec4<f32>; @compute @workgroup_size(1) fn run() { let x = a + b + c; }";
    let s = stage(source, "run", StageKind::Compute);
    let layout = ResourceLayout::from_stages(&[&s], |name, kind| {
        Ok((
            match name {
                "a" => BindingSource::Property(PropertyId::new(name)),
                "b" => BindingSource::Engine(EngineSemantic::named(name)),
                _ => BindingSource::Unnamed,
            },
            kind,
        ))
    })
    .unwrap();
    assert!(matches!(
        binding(&layout, 0, 0).source,
        BindingSource::Property(_)
    ));
    assert!(matches!(
        binding(&layout, 0, 1).source,
        BindingSource::Engine(_)
    ));
    assert_eq!(binding(&layout, 0, 2).source, BindingSource::Unnamed);
}

#[test]
fn declarations_may_narrow_but_not_change_resource_class() {
    let s = stage(
        "@group(0) @binding(0) var image: texture_2d<f32>; @group(0) @binding(1) var samp: sampler; @fragment fn fs() -> @location(0) vec4<f32> { return textureSample(image, samp, vec2<f32>(0.0)); }",
        "fs",
        StageKind::Fragment,
    );
    let layout = ResourceLayout::from_stages(&[&s], |name, kind| {
        Ok((
            BindingSource::Unnamed,
            match name {
                "image" => kind.unfilterable(),
                "samp" => ResourceKind::Sampler(SamplerBindingType::NonFiltering),
                _ => kind,
            },
        ))
    })
    .unwrap();
    assert!(matches!(
        binding(&layout, 0, 0).kind,
        ResourceKind::Texture {
            sample: TextureSampleType::Float { filterable: false },
            ..
        }
    ));
    assert_eq!(
        binding(&layout, 0, 1).kind,
        ResourceKind::Sampler(SamplerBindingType::NonFiltering)
    );
    let error = ResourceLayout::from_stages(&[&s], |_, kind| {
        Ok((
            BindingSource::Unnamed,
            ResourceKind::Uniform {
                min_size: kind.min_size(),
            },
        ))
    })
    .unwrap_err();
    assert!(matches!(error, LayoutError::Mismatch { .. }));
}

#[test]
fn type_and_engine_semantic_disagreements_conflict() {
    let s = stages();
    let mut params_seen = false;
    let error = ResourceLayout::from_stages(&[&s[0], &s[1]], |name, kind| {
        let semantic = if name == "params" {
            let value = if params_seen { "second" } else { "first" };
            params_seen = true;
            value
        } else {
            name
        };
        Ok((BindingSource::Engine(EngineSemantic::named(semantic)), kind))
    })
    .unwrap_err();
    assert!(matches!(error, LayoutError::Conflict { .. }));
    let other = stage(
        "struct Params { value: vec4<f32> } @group(0) @binding(0) var<storage, read> params: Params; @vertex fn vs() -> @builtin(position) vec4<f32> { return params.value; }",
        "vs",
        StageKind::Vertex,
    );
    let error = ResourceLayout::from_stages(&[&s[0], &other], unnamed()).unwrap_err();
    assert!(matches!(error, LayoutError::Conflict { .. }));
}

/// The source kept for one uniform when the vertex stage names `first` and the fragment stage
/// names `second`.
fn merged_source(
    first: BindingSource,
    second: BindingSource,
) -> Result<BindingSource, LayoutError> {
    let source = "@group(0) @binding(0) var<uniform> tint: vec4<f32>; @vertex fn vs() -> @builtin(position) vec4<f32> { return tint; } @fragment fn fs() -> @location(0) vec4<f32> { return tint; }";
    let vertex = stage(source, "vs", StageKind::Vertex);
    let fragment = stage(source, "fs", StageKind::Fragment);
    let mut sources = [first, second].into_iter();
    let layout = ResourceLayout::from_stages(&[&vertex, &fragment], |_, kind| {
        Ok((sources.next().unwrap(), kind))
    })?;
    Ok(binding(&layout, 0, 0).source.clone())
}

fn property(name: &str) -> BindingSource {
    BindingSource::Property(PropertyId::new(name))
}

#[test]
fn a_named_source_is_kept_when_a_later_stage_leaves_it_unnamed() {
    for named in [
        property("a"),
        BindingSource::Engine(EngineSemantic::named("a")),
    ] {
        let kept = merged_source(named.clone(), BindingSource::Unnamed).unwrap();
        assert_eq!(kept, named);
    }
}

#[test]
fn a_later_named_source_replaces_an_unnamed_one() {
    for named in [
        property("a"),
        BindingSource::Engine(EngineSemantic::named("a")),
    ] {
        let kept = merged_source(BindingSource::Unnamed, named.clone()).unwrap();
        assert_eq!(kept, named);
    }
}

#[test]
fn two_different_named_sources_conflict_and_equal_ones_merge() {
    let engine = BindingSource::Engine(EngineSemantic::named("a"));
    for (first, second) in [
        (property("a"), property("b")),
        (property("a"), engine.clone()),
        (engine, property("a")),
    ] {
        let error = merged_source(first, second).unwrap_err();
        assert!(matches!(error, LayoutError::Conflict { .. }), "{error}");
    }
    assert_eq!(
        merged_source(property("a"), property("a")).unwrap(),
        property("a")
    );
}

#[test]
fn refusal_names_resource_address_and_reason() {
    let s = stage(
        "@group(2) @binding(7) var<uniform> blocked: vec4<f32>; @compute @workgroup_size(1) fn run() { let x = blocked; }",
        "run",
        StageKind::Compute,
    );
    let error = ResourceLayout::from_stages(&[&s], |_, _| Err("caller refused it".into()))
        .unwrap_err()
        .to_string();
    for part in ["blocked", "2", "7", "caller refused it"] {
        assert!(error.contains(part), "{error}");
    }
}

#[test]
fn unfilterable_only_changes_float_textures() {
    let float = ResourceKind::Texture {
        dimension: TextureViewDimension::D2,
        sample: TextureSampleType::Float { filterable: true },
        multisampled: false,
    };
    assert_eq!(
        float.unfilterable(),
        ResourceKind::Texture {
            dimension: TextureViewDimension::D2,
            sample: TextureSampleType::Float { filterable: false },
            multisampled: false
        }
    );
    let depth = ResourceKind::Texture {
        dimension: TextureViewDimension::D2,
        sample: TextureSampleType::Depth,
        multisampled: false,
    };
    assert_eq!(depth.unfilterable(), depth);
    assert_eq!(
        ResourceKind::Uniform { min_size: 8 }.unfilterable(),
        ResourceKind::Uniform { min_size: 8 }
    );
}

#[test]
fn reflected_layout_is_accepted_as_the_stage_declarations() {
    let s = stages();
    let layout = ResourceLayout::from_stages(&[&s[0], &s[1]], unnamed()).unwrap();
    let declared = s
        .iter()
        .map(|stage| {
            stage.with_declarations(StageDeclarations {
                resources: layout.clone(),
                constants: vec![],
            })
        })
        .collect::<Vec<_>>();
    assert!(ProgramLayout::build(&[&declared[0], &declared[1]]).is_ok());
}

const SPIRV_SOURCE: &str = "
@group(0) @binding(0) var<uniform> tint: vec4<f32>;
@group(1) @binding(3) var image: texture_2d<f32>;
@fragment fn fs() -> @location(0) vec4<f32> { return textureLoad(image, vec2<i32>(0), 0) + tint; }";

fn spirv_words() -> Vec<u32> {
    stage_spirv(SPIRV_SOURCE, "fs", naga::ShaderStage::Fragment)
}

fn spirv_bytes() -> Vec<u8> {
    spirv_words()
        .iter()
        .flat_map(|word| word.to_le_bytes())
        .collect()
}

fn loaded() -> StageProgram {
    StageProgram::from_spirv_bytes(&spirv_bytes(), "fs", StageKind::Fragment).unwrap()
}

#[test]
fn a_stage_loaded_from_bytes_equals_one_made_from_the_words() {
    let from_words = StageProgram::new(
        StageModule {
            source: StageSource::SpirV(Arc::from(spirv_words())),
            entry_point: "fs".into(),
            kind: StageKind::Fragment,
        },
        StageDeclarations::default(),
    )
    .unwrap();
    let from_bytes = loaded();
    assert_eq!(from_bytes.content_key(), from_words.content_key());
    assert_eq!(from_bytes.reflected(), from_words.reflected());
    assert_eq!(from_bytes.reflected().len(), 2);
}

#[test]
fn spirv_bytes_that_are_not_whole_words_are_refused_with_their_length() {
    for extra in 1..=3 {
        let mut bytes = spirv_bytes();
        bytes.extend(std::iter::repeat_n(0, extra));
        let error = StageProgram::from_spirv_bytes(&bytes, "fs", StageKind::Fragment).unwrap_err();
        assert!(
            matches!(&error, ModuleError::Parse(reason) if reason.contains(&bytes.len().to_string())),
            "{error}"
        );
    }
}

#[test]
fn a_stage_loaded_with_a_wrong_entry_name_is_refused() {
    let error =
        StageProgram::from_spirv_bytes(&spirv_bytes(), "main", StageKind::Fragment).unwrap_err();
    assert_eq!(
        error,
        ModuleError::EntryPointMissing {
            name: "main".into(),
            kind: StageKind::Fragment
        }
    );
}

#[test]
fn reflected_resources_declare_everything_a_loaded_stage_uses() {
    let stage = loaded();
    assert!(ProgramLayout::build(&[&stage]).is_err());
    let declared = stage.with_reflected_resources(unnamed()).unwrap();
    let resources = &declared.declarations().resources;
    assert_eq!(resources.bindings.len(), 2);
    assert_eq!(binding(resources, 0, 0).visibility, ShaderStages::FRAGMENT);
    assert_eq!(binding(resources, 1, 3).visibility, ShaderStages::FRAGMENT);
    assert!(ProgramLayout::build(&[&declared]).is_ok());
}

#[test]
fn reflected_resources_keep_the_declared_constants() {
    let constants = vec![BoundConstantLayout {
        at: BindingAddress { set: 0, binding: 0 },
        layout: ConstantLayout {
            name: "Tint".into(),
            byte_size: 16,
            members: vec![],
        },
    }];
    let declared = loaded()
        .with_declarations(StageDeclarations {
            resources: ResourceLayout::default(),
            constants: constants.clone(),
        })
        .with_reflected_resources(unnamed())
        .unwrap();
    assert_eq!(declared.declarations().constants, constants);
    assert_eq!(declared.declarations().resources.bindings.len(), 2);
}

#[test]
fn a_refused_resource_of_a_loaded_stage_is_named_with_its_address() {
    let error = loaded()
        .with_reflected_resources(|name, kind| {
            if name == "image" {
                Err("no such texture".into())
            } else {
                Ok((BindingSource::Unnamed, kind))
            }
        })
        .unwrap_err()
        .to_string();
    for part in ["image", "1", "3", "no such texture"] {
        assert!(error.contains(part), "{error}");
    }
}
