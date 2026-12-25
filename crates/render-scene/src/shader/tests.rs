//! Behavioural claims about the environment shader.
//!
//! These validate the WGSL on the CPU with the same front end `wgpu` uses, so a
//! shader fault is a failing test rather than a black window on a machine with
//! a GPU attached.

use super::{
    ENVIRONMENT_WGSL, FLAG_AMBIENT_OCCLUSION, FLAG_BURLEY_DIFFUSE, FLAG_DIELECTRIC_SPECULAR,
    FLAG_EMISSION_COLOR, FLAG_LAMBERT_DIFFUSE, FLAG_NORMAL, FLAG_ROUGH_METAL,
    FLAG_SELF_ILLUMINATION, FLAG_SPECULAR_DISABLED, MASKED_ENTRY_POINT, OPAQUE_ENTRY_POINT,
    TERRAIN_FRAGMENT_ENTRY_POINT, TERRAIN_VERTEX_ENTRY_POINT, TERRAIN_WGSL, VERTEX_ENTRY_POINT,
};
use crate::terrain_uniform::TERRAIN_UNIFORM_BYTES;
use naga::valid::{Capabilities, ValidationFlags, Validator};

/// Parses and validates the shader, returning the module and its type info.
fn validate() -> naga::Module {
    let module = naga::front::wgsl::parse_str(ENVIRONMENT_WGSL)
        .unwrap_or_else(|error| panic!("the environment shader must parse: {error}"));
    Validator::new(ValidationFlags::all(), Capabilities::all())
        .validate(&module)
        .unwrap_or_else(|error| panic!("the environment shader must validate: {error}"));
    module
}

#[test]
fn the_environment_shader_compiles() {
    // Catching this on the CPU matters because the alternative is discovering
    // it when a device is already up and the failure looks like a blank frame.
    validate();
}

#[test]
fn every_entry_point_the_pipelines_bind_exists() {
    // The pipeline layer names these as strings, so a rename in the WGSL would
    // otherwise surface only as a run-time pipeline creation failure.
    let module = validate();
    let names: Vec<&str> = module
        .entry_points
        .iter()
        .map(|entry| entry.name.as_str())
        .collect();
    for expected in [VERTEX_ENTRY_POINT, OPAQUE_ENTRY_POINT, MASKED_ENTRY_POINT] {
        assert!(
            names.contains(&expected),
            "entry point {expected} is missing; the shader declares {names:?}"
        );
    }
}

#[test]
fn only_the_masked_entry_point_discards_fragments() {
    // The opaque pipeline writes depth for every fragment it covers. A stray
    // discard there would punch holes that read as missing geometry rather than
    // as a shading fault.
    let module = validate();
    let masked = module
        .entry_points
        .iter()
        .find(|entry| entry.name == MASKED_ENTRY_POINT)
        .expect("the masked entry point exists");
    let opaque = module
        .entry_points
        .iter()
        .find(|entry| entry.name == OPAQUE_ENTRY_POINT)
        .expect("the opaque entry point exists");
    assert!(
        contains_kill(&masked.function),
        "the masked entry point must discard cut-out fragments"
    );
    assert!(
        !contains_kill(&opaque.function),
        "the opaque entry point must not discard"
    );
}

/// Reports whether a function body contains a `discard`, at any nesting depth.
fn contains_kill(function: &naga::Function) -> bool {
    block_contains_kill(&function.body)
}

/// Walks a block and its nested blocks looking for a `discard`.
///
/// A cut-out discard is necessarily guarded by the cutoff comparison, so a
/// search that only looked at top-level statements would never find it.
fn block_contains_kill(block: &naga::Block) -> bool {
    block.iter().any(|statement| match statement {
        naga::Statement::Kill => true,
        naga::Statement::Block(inner) => block_contains_kill(inner),
        naga::Statement::If { accept, reject, .. } => {
            block_contains_kill(accept) || block_contains_kill(reject)
        }
        naga::Statement::Loop {
            body, continuing, ..
        } => block_contains_kill(body) || block_contains_kill(continuing),
        naga::Statement::Switch { cases, .. } => {
            cases.iter().any(|case| block_contains_kill(&case.body))
        }
        _ => false,
    })
}

#[test]
fn the_texture_flags_are_distinct_single_bits() {
    // These are combined with bitwise or, so a duplicated or multi-bit value
    // would silently enable one channel whenever another was requested. The
    // specular value rides above them, so every flag must sit below its shift.
    let flags = [
        FLAG_NORMAL,
        FLAG_ROUGH_METAL,
        FLAG_AMBIENT_OCCLUSION,
        FLAG_SELF_ILLUMINATION,
        FLAG_EMISSION_COLOR,
        FLAG_SPECULAR_DISABLED,
        FLAG_DIELECTRIC_SPECULAR,
        FLAG_BURLEY_DIFFUSE,
        FLAG_LAMBERT_DIFFUSE,
    ];
    for flag in flags {
        assert_eq!(flag.count_ones(), 1, "flag {flag} must be a single bit");
        assert!(
            flag < 1 << super::SPECULAR_SHIFT,
            "flag {flag} overlaps the specular value"
        );
    }
    assert!(
        1_000_000_u32
            .checked_shl(super::SPECULAR_SHIFT)
            .is_some_and(|v| v >> super::SPECULAR_SHIFT == 1_000_000)
    );
    let combined = flags
        .iter()
        .fold(0u32, |accumulator, flag| accumulator | flag);
    assert_eq!(
        combined.count_ones(),
        u32::try_from(flags.len()).expect("the flags fit in a u32"),
        "the flags must not overlap"
    );
}

#[test]
fn the_shader_flags_match_the_wgsl_constants() {
    // The Rust constants are what fill the uniform; the WGSL constants are what
    // test it. If they drift, every material silently samples the wrong maps.
    for (name, value) in [
        ("FLAG_NORMAL", FLAG_NORMAL),
        ("FLAG_ROUGH_METAL", FLAG_ROUGH_METAL),
        ("FLAG_AMBIENT_OCCLUSION", FLAG_AMBIENT_OCCLUSION),
        ("FLAG_SELF_ILLUMINATION", FLAG_SELF_ILLUMINATION),
        ("FLAG_EMISSION_COLOR", FLAG_EMISSION_COLOR),
        ("FLAG_SPECULAR_DISABLED", FLAG_SPECULAR_DISABLED),
        ("FLAG_DIELECTRIC_SPECULAR", FLAG_DIELECTRIC_SPECULAR),
        ("FLAG_BURLEY_DIFFUSE", FLAG_BURLEY_DIFFUSE),
        ("FLAG_LAMBERT_DIFFUSE", FLAG_LAMBERT_DIFFUSE),
        ("SPECULAR_SHIFT", super::SPECULAR_SHIFT),
    ] {
        let declaration = format!("const {name}: u32 = {value}u;");
        assert!(
            ENVIRONMENT_WGSL.contains(&declaration),
            "the shader must declare `{declaration}`"
        );
    }
}

/// Parses and validates the terrain shader, returning the module.
fn validate_terrain() -> naga::Module {
    let module = naga::front::wgsl::parse_str(TERRAIN_WGSL)
        .unwrap_or_else(|error| panic!("the terrain shader must parse: {error}"));
    Validator::new(ValidationFlags::all(), Capabilities::all())
        .validate(&module)
        .unwrap_or_else(|error| panic!("the terrain shader must validate: {error}"));
    module
}

#[test]
fn the_terrain_shader_compiles() {
    validate_terrain();
}

#[test]
fn the_terrain_entry_points_the_pipeline_binds_exist() {
    let module = validate_terrain();
    let names: Vec<&str> = module
        .entry_points
        .iter()
        .map(|entry| entry.name.as_str())
        .collect();
    for expected in [TERRAIN_VERTEX_ENTRY_POINT, TERRAIN_FRAGMENT_ENTRY_POINT] {
        assert!(
            names.contains(&expected),
            "entry point {expected} is missing; the shader declares {names:?}"
        );
    }
}

#[test]
fn the_terrain_block_is_the_size_the_encoder_writes() {
    // The encoder packs this block byte by byte and the shader reads it as a
    // struct. Nothing else connects the two, so a field added on one side alone
    // would not fail to compile - it would shift every field after it and
    // render the world in whichever materials the misread bytes happened to
    // name. Measuring the shader's own layout is the only check that catches it.
    let module = validate_terrain();
    let mut layouter = naga::proc::Layouter::default();
    layouter
        .update(module.to_ctx())
        .expect("the terrain shader's types must lay out");

    let (handle, _) = module
        .types
        .iter()
        .find(|(_, ty)| ty.name.as_deref() == Some("Terrain"))
        .expect("the terrain shader must declare a `Terrain` uniform block");

    assert_eq!(
        u64::from(layouter[handle].size),
        TERRAIN_UNIFORM_BYTES as u64,
        "the WGSL `Terrain` block and the encoded block must agree in size"
    );
}

#[test]
fn named_raster_extent_has_exact_frame_offsets_in_both_shaders() {
    for module in [validate(), validate_terrain()] {
        let (_, frame) = module
            .types
            .iter()
            .find(|(_, ty)| ty.name.as_deref() == Some("Frame"))
            .unwrap();
        let naga::TypeInner::Struct { members, span } = &frame.inner else {
            panic!("Frame must remain a uniform struct");
        };
        assert_eq!(*span as usize, crate::frame::FRAME_UNIFORM_BYTES);
        let offsets: Vec<_> = members
            .iter()
            .map(|member| (member.name.as_deref().unwrap(), member.offset))
            .collect();
        assert_eq!(
            offsets,
            [
                ("view_projection", 0),
                ("camera_position", 64),
                ("sun_direction", 80),
                ("sun_irradiance", 96),
                ("ambient_sky", 112),
                ("ambient_ground", 128),
                ("grading", 144),
                ("diffuse_sh", 160),
                ("lighting_options", 304),
                ("raster_viewport", 320),
            ]
        );
    }
}

#[test]
fn material_prefix_and_integer_selector_tails_match_the_encoder_layout() {
    let module = validate();
    let (_, material) = module
        .types
        .iter()
        .find(|(_, ty)| ty.name.as_deref() == Some("Material"))
        .unwrap();
    let naga::TypeInner::Struct { members, span } = &material.inner else {
        panic!("Material must be a uniform struct");
    };
    assert_eq!(*span, 576);
    assert_eq!(*span as usize, crate::pipeline::MATERIAL_UNIFORM_BYTES);
    for (name, offset) in [
        ("alpha_cutoff", 0),
        ("roughness", 4),
        ("metalness", 8),
        ("texture_flags", 12),
        ("fade_policy", 432),
        ("scalar_channels", 448),
        ("self_illumination_channel", 496),
        ("emission_red", 500),
        ("emission_green", 504),
        ("emission_blue", 508),
        ("packed_atlas_channels", 512),
    ] {
        let member = members
            .iter()
            .find(|m| m.name.as_deref() == Some(name))
            .unwrap();
        assert_eq!(member.offset, offset, "{name}");
    }
    for name in ["scalar_channels", "packed_atlas_channels"] {
        let member = members
            .iter()
            .find(|m| m.name.as_deref() == Some(name))
            .unwrap();
        let naga::TypeInner::Array { base, stride, .. } = module.types[member.ty].inner else {
            panic!("selector slots must be arrays");
        };
        assert_eq!(stride, 16);
        assert!(matches!(
            module.types[base].inner,
            naga::TypeInner::Vector {
                size: naga::VectorSize::Quad,
                scalar: naga::Scalar {
                    kind: naga::ScalarKind::Sint,
                    width: 4
                }
            }
        ));
    }
}
