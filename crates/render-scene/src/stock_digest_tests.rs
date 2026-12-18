//! Golden digest test for the stock render artefacts.
//!
//! Pins the exact bytes of stock artefacts as they are today: an explicit
//! byte encoding of the `VertexLayoutSpec` from `object::layout::vertex_layout`, the
//! `geometry::pack_vertices` and `skinning::pack_skinned_vertices` bytes of a
//! fixed mesh, an explicit byte encoding of each `PipelineKey::from_material`
//! result, and, for each anisotropy level the stock path can request, every
//! field of the `SamplerDescriptor` the material path builds. Rust's std does not
//! promise stable `Debug` output, so no `Debug` text is digested here: every
//! artefact is built from explicit field-by-field encodings, with exhaustive
//! matches for the enums, so a new variant fails to compile and a changed field
//! changes the digest. Each artefact becomes one line
//! `<name> <sha256 lowercase hex>` in `src/stock_digest.expected`; the test
//! recomputes every line and fails naming each artefact that differs.
//!
//! To re-record after an intentional change, run with
//! `RENDER_SCENE_UPDATE_DIGEST=1`; the test then rewrites the expectation file
//! and passes. Artefacts appear in a fixed source order.
//!
//! To see the bytes behind a changed digest, set `RENDER_SCENE_DIGEST_DUMP` to a directory;
//! the test writes one file per artefact there, before and after the change, for a plain diff.
//! The `context_source_map` artefact lists every configuration with its contexts, entries and
//! composed-source indices, or the reason the configuration is refused.

use std::path::PathBuf;

use sha2::{Digest, Sha256};
use worldrunner_render_plan::{
    BillboardPolicy, SceneAlphaMode, SceneBlend, SceneBlendKind, SceneEmissionColor, SceneMaterial,
    SceneMaterialParts, SceneMeshLod, SceneSkinInfluence, SkeletonHandle, TextureAnisotropy,
    TextureHandle,
};

use worldrunner_render_program::runtime::VertexBufferSpec;

use crate::{
    geometry::pack_vertices,
    object::layout::{GeometryLayout, vertex_layout},
    object::program::{frame_bindings_for_digest, material_bindings_of},
    pipeline::{MaskCoverage, MaterialSampling, MaterialUniform, PipelineKey},
    skinning::pack_skinned_vertices,
    terrain::program::Screen,
    upload::material_sampler_descriptor,
};

/// Environment variable that rewrites the expectation file instead of checking it.
const UPDATE_ENV: &str = "RENDER_SCENE_UPDATE_DIGEST";

/// Environment variable naming a directory to receive every artefact's bytes, one file per
/// artefact, so a changed digest can be reviewed as a diff of the bytes behind it.
const DUMP_ENV: &str = "RENDER_SCENE_DIGEST_DUMP";

/// Micro-units in one whole unit, matching the scene domain's scale.
const MICRO: i64 = 1_000_000;

/// Builds the fixed triangle the packer digests are made from. Every packed field carries a
/// distinct value (position, normal, texcoord, tangent, vertex occlusion and, through
/// `billboard`, the mode word), so a change to any field's encoding shows in the digest.
fn fixed_lod(billboard: Option<BillboardPolicy>) -> SceneMeshLod {
    let vertex = |position: [i64; 3], texcoord: [i64; 2]| worldrunner_render_plan::SceneVertex {
        tangent_micro: Some([MICRO, 0, 0, -MICRO]),
        position_millimeters: position,
        normal_micro: [0, 0, MICRO],
        texcoord_micro: texcoord,
    };
    SceneMeshLod::new(
        0,
        vec![
            vertex([0, 0, 0], [0, 0]),
            vertex([1_250, -40, 7], [750_000, 125_000]),
            vertex([-30, 980, 15], [62_500, 1_500_000]),
        ],
        vec![0, 1, 2],
        billboard,
    )
    .expect("the fixed triangle is a valid level")
    .with_vertex_occlusion(vec![1_000_000, 437_500, 0])
    .expect("one occlusion value per vertex")
}

/// Builds the fixed skinned version of the same mesh: a single joint, a split pair, and the
/// explicit zero row the scene domain admits.
fn fixed_skinned_lod() -> SceneMeshLod {
    fixed_lod(None)
        .with_skin_influences(
            SkeletonHandle::from_raw(0),
            vec![
                SceneSkinInfluence {
                    joints: [0, 0, 0, 0],
                    weights: [255, 0, 0, 0],
                },
                SceneSkinInfluence {
                    joints: [1, 2, 0, 0],
                    weights: [128, 127, 0, 0],
                },
                SceneSkinInfluence {
                    joints: [0, 0, 0, 0],
                    weights: [0, 0, 0, 0],
                },
            ],
        )
        .expect("each influence row sums to 255 or 0")
}

/// Builds a stock material with one optional texture slot present.
fn textured_material(slot: impl Fn(&mut SceneMaterialParts)) -> SceneMaterial {
    let mut parts = SceneMaterialParts {
        albedo: TextureHandle::from_raw(0),
        normal: None,
        roughness_metallic: None,
        ambient_occlusion: None,
        self_illumination: None,
        roughness_micro: 1_000_000,
        metalness_micro: 1_000_000,
        alpha_mode: SceneAlphaMode::Opaque,
        double_sided: false,
    };
    slot(&mut parts);
    SceneMaterial::new(parts).expect("the fixture material carries in-range scalars")
}

fn stock_material() -> SceneMaterial {
    textured_material(|_| {})
}

pub(crate) fn push_u8(bytes: &mut Vec<u8>, value: u8) {
    bytes.push(value);
}

fn push_u16(bytes: &mut Vec<u8>, value: u16) {
    bytes.extend_from_slice(&value.to_le_bytes());
}

pub(crate) fn push_u32(bytes: &mut Vec<u8>, value: u32) {
    bytes.extend_from_slice(&value.to_le_bytes());
}

pub(crate) fn push_u64(bytes: &mut Vec<u8>, value: u64) {
    bytes.extend_from_slice(&value.to_le_bytes());
}

/// Appends an `f32` as its IEEE 754 bit pattern, little-endian.
pub(crate) fn push_f32(bytes: &mut Vec<u8>, value: f32) {
    bytes.extend_from_slice(&value.to_bits().to_le_bytes());
}

/// Appends a boolean as one byte.
pub(crate) fn push_bool(bytes: &mut Vec<u8>, value: bool) {
    bytes.push(u8::from(value));
}

/// The explicit byte for a `wgpu::VertexFormat`. The match is exhaustive over every
/// variant of the pinned wgpu-types version, so a new variant fails to compile here.
fn push_vertex_format(bytes: &mut Vec<u8>, format: wgpu::VertexFormat) {
    let byte = match format {
        wgpu::VertexFormat::Uint8 => 0,
        wgpu::VertexFormat::Uint8x2 => 1,
        wgpu::VertexFormat::Uint8x4 => 2,
        wgpu::VertexFormat::Sint8 => 3,
        wgpu::VertexFormat::Sint8x2 => 4,
        wgpu::VertexFormat::Sint8x4 => 5,
        wgpu::VertexFormat::Unorm8 => 6,
        wgpu::VertexFormat::Unorm8x2 => 7,
        wgpu::VertexFormat::Unorm8x4 => 8,
        wgpu::VertexFormat::Snorm8 => 9,
        wgpu::VertexFormat::Snorm8x2 => 10,
        wgpu::VertexFormat::Snorm8x4 => 11,
        wgpu::VertexFormat::Uint16 => 12,
        wgpu::VertexFormat::Uint16x2 => 13,
        wgpu::VertexFormat::Uint16x4 => 14,
        wgpu::VertexFormat::Sint16 => 15,
        wgpu::VertexFormat::Sint16x2 => 16,
        wgpu::VertexFormat::Sint16x4 => 17,
        wgpu::VertexFormat::Unorm16 => 18,
        wgpu::VertexFormat::Unorm16x2 => 19,
        wgpu::VertexFormat::Unorm16x4 => 20,
        wgpu::VertexFormat::Snorm16 => 21,
        wgpu::VertexFormat::Snorm16x2 => 22,
        wgpu::VertexFormat::Snorm16x4 => 23,
        wgpu::VertexFormat::Float16 => 24,
        wgpu::VertexFormat::Float16x2 => 25,
        wgpu::VertexFormat::Float16x4 => 26,
        wgpu::VertexFormat::Float32 => 27,
        wgpu::VertexFormat::Float32x2 => 28,
        wgpu::VertexFormat::Float32x3 => 29,
        wgpu::VertexFormat::Float32x4 => 30,
        wgpu::VertexFormat::Uint32 => 31,
        wgpu::VertexFormat::Uint32x2 => 32,
        wgpu::VertexFormat::Uint32x3 => 33,
        wgpu::VertexFormat::Uint32x4 => 34,
        wgpu::VertexFormat::Sint32 => 35,
        wgpu::VertexFormat::Sint32x2 => 36,
        wgpu::VertexFormat::Sint32x3 => 37,
        wgpu::VertexFormat::Sint32x4 => 38,
        wgpu::VertexFormat::Float64 => 39,
        wgpu::VertexFormat::Float64x2 => 40,
        wgpu::VertexFormat::Float64x3 => 41,
        wgpu::VertexFormat::Float64x4 => 42,
        wgpu::VertexFormat::Unorm10_10_10_2 => 43,
        wgpu::VertexFormat::Unorm8x4Bgra => 44,
    };
    push_u8(bytes, byte);
}

/// The explicit byte for a `wgpu::VertexStepMode`.
fn push_step_mode(bytes: &mut Vec<u8>, step: wgpu::VertexStepMode) {
    push_u8(
        bytes,
        match step {
            wgpu::VertexStepMode::Vertex => 0,
            wgpu::VertexStepMode::Instance => 1,
        },
    );
}

/// The explicit byte for a `MaskCoverage` variant.
fn push_coverage(bytes: &mut Vec<u8>, coverage: MaskCoverage) {
    push_u8(
        bytes,
        match coverage {
            MaskCoverage::Cutoff => 0,
            MaskCoverage::Multisample => 1,
        },
    );
}

/// The explicit byte for a `MaterialSampling` variant.
fn push_sampling(bytes: &mut Vec<u8>, sampling: MaterialSampling) {
    push_u8(
        bytes,
        match sampling {
            MaterialSampling::Surface => 0,
            MaterialSampling::Impostor => 1,
        },
    );
}

/// The explicit byte for a `wgpu::AddressMode` variant.
fn push_address_mode(bytes: &mut Vec<u8>, mode: wgpu::AddressMode) {
    push_u8(
        bytes,
        match mode {
            wgpu::AddressMode::ClampToEdge => 0,
            wgpu::AddressMode::Repeat => 1,
            wgpu::AddressMode::MirrorRepeat => 2,
            wgpu::AddressMode::ClampToBorder => 3,
        },
    );
}

/// The explicit byte for a `wgpu::FilterMode` variant.
fn push_filter_mode(bytes: &mut Vec<u8>, filter: wgpu::FilterMode) {
    push_u8(
        bytes,
        match filter {
            wgpu::FilterMode::Nearest => 0,
            wgpu::FilterMode::Linear => 1,
        },
    );
}

/// The explicit byte for a `wgpu::MipmapFilterMode` variant.
fn push_mipmap_filter_mode(bytes: &mut Vec<u8>, filter: wgpu::MipmapFilterMode) {
    push_u8(
        bytes,
        match filter {
            wgpu::MipmapFilterMode::Nearest => 0,
            wgpu::MipmapFilterMode::Linear => 1,
        },
    );
}

/// The explicit byte for a `wgpu::CompareFunction` variant. The match is exhaustive over
/// every variant of the pinned wgpu-types version, so a new variant fails to compile.
pub(crate) fn push_compare_function(bytes: &mut Vec<u8>, compare: wgpu::CompareFunction) {
    let byte = match compare {
        wgpu::CompareFunction::Never => 0,
        wgpu::CompareFunction::Less => 1,
        wgpu::CompareFunction::Equal => 2,
        wgpu::CompareFunction::LessEqual => 3,
        wgpu::CompareFunction::Greater => 4,
        wgpu::CompareFunction::NotEqual => 5,
        wgpu::CompareFunction::GreaterEqual => 6,
        wgpu::CompareFunction::Always => 7,
    };
    push_u8(bytes, byte);
}

/// The explicit byte for a `wgpu::SamplerBorderColor` variant.
fn push_border_color(bytes: &mut Vec<u8>, color: wgpu::SamplerBorderColor) {
    push_u8(
        bytes,
        match color {
            wgpu::SamplerBorderColor::TransparentBlack => 0,
            wgpu::SamplerBorderColor::OpaqueBlack => 1,
            wgpu::SamplerBorderColor::OpaqueWhite => 2,
            wgpu::SamplerBorderColor::Zero => 3,
        },
    );
}

/// Encodes one `wgpu::VertexAttribute`: format byte, offset and shader location as
/// little-endian integers.
fn push_attribute(bytes: &mut Vec<u8>, attribute: &wgpu::VertexAttribute) {
    push_vertex_format(bytes, attribute.format);
    push_u64(bytes, attribute.offset);
    push_u32(bytes, attribute.shader_location);
}

/// Encodes every field of one `VertexBufferSpec`: stride, step mode and each attribute in
/// order.
fn push_buffer_spec(bytes: &mut Vec<u8>, buffer: &VertexBufferSpec) {
    let VertexBufferSpec {
        stride,
        step,
        attributes,
    } = buffer;
    push_u64(bytes, *stride);
    push_step_mode(bytes, *step);
    push_u64(bytes, count(attributes.len()));
    for attribute in attributes {
        push_attribute(bytes, attribute);
    }
}

/// Encodes every field of a `PipelineKey`: coverage and sampling as explicit variant
/// bytes, then each boolean as one byte. The destructuring names every field, so a new
/// field fails to compile here instead of being left out of the digest.
fn push_pipeline_key(bytes: &mut Vec<u8>, key: PipelineKey) {
    let PipelineKey {
        coverage,
        sampling,
        relief,
        masked,
        double_sided,
    } = key;
    push_coverage(bytes, coverage);
    push_sampling(bytes, sampling);
    push_bool(bytes, relief);
    push_bool(bytes, masked);
    push_bool(bytes, double_sided);
}

/// A collection length as a fixed-width integer.
pub(crate) fn count(len: usize) -> u64 {
    u64::try_from(len).expect("a test artefact has fewer than 2^64 parts")
}

/// Encodes every field of the stock sampler descriptor the material path builds except its
/// label: the address modes, filters, lod clamps as `f32` bits, the compare option, the
/// anisotropy clamp and the border color option.
fn encode_sampler_descriptor(bytes: &mut Vec<u8>, descriptor: &wgpu::SamplerDescriptor<'static>) {
    // The label names the sampler for debugging and does not affect sampling.
    push_address_mode(bytes, descriptor.address_mode_u);
    push_address_mode(bytes, descriptor.address_mode_v);
    push_address_mode(bytes, descriptor.address_mode_w);
    push_filter_mode(bytes, descriptor.mag_filter);
    push_filter_mode(bytes, descriptor.min_filter);
    push_mipmap_filter_mode(bytes, descriptor.mipmap_filter);
    push_f32(bytes, descriptor.lod_min_clamp);
    push_f32(bytes, descriptor.lod_max_clamp);
    match descriptor.compare {
        None => push_u8(bytes, 0),
        Some(compare) => {
            push_u8(bytes, 1);
            push_compare_function(bytes, compare);
        }
    }
    push_u16(bytes, descriptor.anisotropy_clamp);
    match descriptor.border_color {
        None => push_u8(bytes, 0),
        Some(color) => {
            push_u8(bytes, 1);
            push_border_color(bytes, color);
        }
    }
}

/// The explicit byte for a `wgpu::TextureViewDimension` variant, exhaustive over the pinned
/// wgpu-types version so a new variant fails to compile here.
fn push_view_dimension(bytes: &mut Vec<u8>, dimension: wgpu::TextureViewDimension) {
    push_u8(
        bytes,
        match dimension {
            wgpu::TextureViewDimension::D1 => 0,
            wgpu::TextureViewDimension::D2 => 1,
            wgpu::TextureViewDimension::D2Array => 2,
            wgpu::TextureViewDimension::Cube => 3,
            wgpu::TextureViewDimension::CubeArray => 4,
            wgpu::TextureViewDimension::D3 => 5,
        },
    );
}

/// The explicit bytes for a `wgpu::TextureSampleType` variant and its `Float` filterable flag,
/// exhaustive over the pinned wgpu-types version.
fn push_sample_type(bytes: &mut Vec<u8>, sample: wgpu::TextureSampleType) {
    match sample {
        wgpu::TextureSampleType::Float { filterable } => {
            push_u8(bytes, 0);
            push_bool(bytes, filterable);
        }
        wgpu::TextureSampleType::Depth => push_u8(bytes, 1),
        wgpu::TextureSampleType::Sint => push_u8(bytes, 2),
        wgpu::TextureSampleType::Uint => push_u8(bytes, 3),
    }
}

/// The explicit byte for a `wgpu::SamplerBindingType` variant, exhaustive over the pinned
/// wgpu-types version.
fn push_sampler_binding_type(bytes: &mut Vec<u8>, binding: wgpu::SamplerBindingType) {
    push_u8(
        bytes,
        match binding {
            wgpu::SamplerBindingType::Filtering => 0,
            wgpu::SamplerBindingType::NonFiltering => 1,
            wgpu::SamplerBindingType::Comparison => 2,
        },
    );
}

/// The explicit byte for a `worldrunner_render_program::binding::StorageAccess` variant.
fn push_storage_access(
    bytes: &mut Vec<u8>,
    access: worldrunner_render_program::binding::StorageAccess,
) {
    push_u8(
        bytes,
        match access {
            worldrunner_render_program::binding::StorageAccess::ReadOnly => 0,
            worldrunner_render_program::binding::StorageAccess::ReadWrite => 1,
        },
    );
}

/// The explicit bytes for a `ResourceKind` variant: a variant byte, then that variant's own
/// fields. Exhaustive over every variant, so a new kind fails to compile here.
fn push_resource_kind(
    bytes: &mut Vec<u8>,
    kind: worldrunner_render_program::binding::ResourceKind,
) {
    use worldrunner_render_program::binding::ResourceKind;
    match kind {
        ResourceKind::Uniform { min_size } => {
            push_u8(bytes, 0);
            push_u64(bytes, min_size);
        }
        ResourceKind::Storage { access, min_size } => {
            push_u8(bytes, 1);
            push_storage_access(bytes, access);
            push_u64(bytes, min_size);
        }
        ResourceKind::Texture {
            dimension,
            sample,
            multisampled,
        } => {
            push_u8(bytes, 2);
            push_view_dimension(bytes, dimension);
            push_sample_type(bytes, sample);
            push_bool(bytes, multisampled);
        }
        ResourceKind::Sampler(binding) => {
            push_u8(bytes, 3);
            push_sampler_binding_type(bytes, binding);
        }
        ResourceKind::StorageImage { .. } => {
            panic!("object binding lists declare no storage image; one needs an explicit encoding")
        }
    }
}

/// Encodes one `ResourceBinding` field by field: the set and binding, the semantic name as
/// length-prefixed bytes, the visibility as its `ShaderStages` bits, and the kind.
fn push_resource_binding(
    bytes: &mut Vec<u8>,
    binding: worldrunner_render_program::binding::ResourceBinding,
) {
    use worldrunner_render_program::binding::{BindingSource, ResourceBinding};
    let ResourceBinding {
        at,
        source,
        visibility,
        kind,
    } = binding;
    push_u32(bytes, at.set);
    push_u32(bytes, at.binding);
    let name = match source {
        BindingSource::Property(property) => {
            push_u8(bytes, 0);
            property.as_str().to_owned()
        }
        BindingSource::Engine(semantic) => {
            push_u8(bytes, 1);
            semantic.name().to_owned()
        }
        BindingSource::Unnamed => {
            push_u8(bytes, 2);
            String::new()
        }
        // `BindingSource` is `#[non_exhaustive]` outside its own crate, so no match over it
        // can be exhaustive; a new variant lands here and fails loudly instead of being
        // silently left out of the digest.
        _ => panic!("a new BindingSource variant needs an explicit encoding"),
    };
    push_u64(bytes, count(name.len()));
    bytes.extend_from_slice(name.as_bytes());
    push_u32(bytes, visibility.bits());
    push_resource_kind(bytes, kind);
}

/// Encodes a whole binding list: its length, then every binding.
fn push_binding_list(
    bytes: &mut Vec<u8>,
    layout: worldrunner_render_program::binding::ResourceLayout,
) {
    push_u64(bytes, count(layout.bindings.len()));
    for binding in layout.bindings {
        push_resource_binding(bytes, binding);
    }
}

/// The explicit byte for a `Screen` variant, exhaustive over every variant so a new one fails
/// to compile here.
const fn screen_variant_byte(screen: Screen) -> u8 {
    match screen {
        Screen::Ambient => 0,
        Screen::AmbientGather => 1,
        Screen::Reflection => 2,
        Screen::ReflectionGather => 3,
        Screen::Camera => 4,
    }
}

/// Section 1: the vertex layouts.
fn push_vertex_layout_artefacts(artefacts: &mut Vec<(String, Vec<u8>)>) {
    // 1. The vertex layouts the object path declares, in source order. Each buffer of the
    //    layout is encoded field by field: stride, step mode and every attribute.
    for (previous, geometry) in [
        (false, GeometryLayout::Static),
        (true, GeometryLayout::Static),
        (false, GeometryLayout::Skinned),
    ] {
        let name = format!(
            "vertex_layout_prev{previous}_{}",
            match geometry {
                GeometryLayout::Static => "static",
                GeometryLayout::Skinned => "skinned",
            }
        );
        let mut bytes = Vec::new();
        let spec = vertex_layout(previous, geometry);
        push_u64(&mut bytes, count(spec.buffers().len()));
        for buffer in spec.buffers() {
            push_buffer_spec(&mut bytes, buffer);
        }
        artefacts.push((name, bytes));
    }
}

/// Section 2: packed vertex bytes.
fn push_packed_vertex_artefacts(artefacts: &mut Vec<(String, Vec<u8>)>) {
    // 2. The packed bytes of the fixed mesh, static and skinned.
    let packed = pack_vertices(&fixed_lod(None)).expect("the fixed mesh packs");
    artefacts.push(("pack_vertices_static".to_string(), packed));
    // CrossQuads packs the fixed mode, like no policy; these two change the mode word.
    for (name, policy) in [
        ("pack_vertices_yaw_locked", BillboardPolicy::YawLocked),
        ("pack_vertices_spherical", BillboardPolicy::Spherical),
    ] {
        let bytes =
            pack_vertices(&fixed_lod(Some(policy))).expect("the fixed billboard mesh packs");
        artefacts.push((name.to_string(), bytes));
    }
    let skinned = pack_skinned_vertices(&fixed_skinned_lod())
        .expect("the fixed mesh packs")
        .expect("the fixed level is skinned");
    artefacts.push(("pack_vertices_skinned".to_string(), skinned));
    // The same fixed mesh with one authored UNORM8 colour pair per vertex, packed by the same
    // function the artefacts above use.
    let colored = fixed_lod(None)
        .with_vertex_colors_rg(vec![[10, 20], [30, 60], [90, 180]])
        .expect("one colour pair per vertex");
    let packed = pack_vertices(&colored).expect("the fixed mesh packs with vertex colors");
    artefacts.push(("pack_vertices_static_colors".to_string(), packed));
}

/// The stock material variants the digest pins, by artefact name prefix.
fn fixture_materials() -> [(&'static str, SceneMaterial); 9] {
    [
        ("material_default", stock_material()),
        (
            "material_normal",
            textured_material(|parts| parts.normal = Some(TextureHandle::from_raw(1))),
        ),
        (
            "material_rough_metal",
            textured_material(|parts| parts.roughness_metallic = Some(TextureHandle::from_raw(2))),
        ),
        (
            "material_ambient_occlusion",
            textured_material(|parts| parts.ambient_occlusion = Some(TextureHandle::from_raw(3))),
        ),
        (
            "material_self_illumination",
            textured_material(|parts| parts.self_illumination = Some(TextureHandle::from_raw(4))),
        ),
        (
            "material_masked",
            textured_material(|parts| {
                parts.alpha_mode = SceneAlphaMode::Mask {
                    cutoff_micro: 501_961,
                }
            }),
        ),
        (
            "material_blended",
            textured_material(|parts| {
                parts.alpha_mode = SceneAlphaMode::Blend(SceneBlend::new(SceneBlendKind::Straight));
            }),
        ),
        (
            "material_double_sided",
            textured_material(|parts| parts.double_sided = true),
        ),
        (
            "material_emission",
            stock_material().with_emission_color(
                SceneEmissionColor::new([12_000_000, 240_000, 48_000_000])
                    .expect("the fixture emission is in range"),
            ),
        ),
    ]
}

/// Section 3: per-material artefacts.
fn push_material_artefacts(artefacts: &mut Vec<(String, Vec<u8>)>) {
    // 3. Each stock material variant: its uniform bytes, pipeline key, sampler and key
    //    features. Double-sided culling lives only in the key and emission only in the
    //    uniform, so both are pinned for every variant. The blend state is in neither.
    let materials = fixture_materials();
    for (name, material) in materials {
        artefacts.push((
            format!("{name}_uniform"),
            MaterialUniform::from_material(&material)
                .to_bytes()
                .to_vec(),
        ));
        let mut key_bytes = Vec::new();
        push_pipeline_key(&mut key_bytes, PipelineKey::from_material(&material));
        artefacts.push((format!("{name}_pipeline_key"), key_bytes));
        // The sampler the material receives on the stock path: `MaterialSamplers::get` builds
        // the descriptor with `material_sampler_descriptor` at the material's own anisotropy,
        // the same pure function the `stock_sampler_aniso*` artefacts pin.
        let mut sampler_bytes = Vec::new();
        encode_sampler_descriptor(
            &mut sampler_bytes,
            &material_sampler_descriptor(material.anisotropy()),
        );
        artefacts.push((format!("{name}_sampler"), sampler_bytes));
        // The pipeline key's feature set, one name per enabled feature in the set's fixed
        // order, each as length-prefixed bytes.
        let mut feature_bytes = Vec::new();
        let features: Vec<String> = PipelineKey::from_material(&material)
            .features()
            .into_iter()
            .map(|feature| feature.as_str().to_owned())
            .collect();
        push_u64(&mut feature_bytes, count(features.len()));
        for feature in &features {
            push_u64(&mut feature_bytes, count(feature.len()));
            feature_bytes.extend_from_slice(feature.as_bytes());
        }
        artefacts.push((format!("{name}_features"), feature_bytes));
    }
}

/// Section 4: the stock sampler at each anisotropy level.
fn push_sampler_artefacts(artefacts: &mut Vec<(String, Vec<u8>)>) {
    // 4. The stock material sampler at every anisotropy level the scene domain accepts,
    //    with every descriptor field pinned.
    for level in [1u16, 2, 4, 8, 16] {
        let anisotropy = TextureAnisotropy::new(level).expect("the domain accepts these levels");
        let mut bytes = Vec::new();
        encode_sampler_descriptor(&mut bytes, &material_sampler_descriptor(anisotropy));
        artefacts.push((format!("stock_sampler_aniso{level}"), bytes));
    }
}

/// Section 5: declared binding lists.
fn push_binding_set_artefacts(artefacts: &mut Vec<(String, Vec<u8>)>) {
    // 5. The binding lists the object programs declare, at the sampled-texture limits the
    //    admission tests pin: the frame group with its previous-frame block, the shadow set of
    //    the receiver flag, every screen variant's set, and the material set of each geometry.
    for sampled in [16u32, 19, 20, 32] {
        let limits = wgpu::Limits {
            max_sampled_textures_per_shader_stage: sampled,
            max_color_attachments: 8,
            max_color_attachment_bytes_per_sample: 64,
            ..Default::default()
        };
        for receiver in [false, true] {
            let mut bytes = Vec::new();
            push_binding_list(&mut bytes, frame_bindings_for_digest(&limits, ""));
            push_binding_list(
                &mut bytes,
                crate::terrain::program::shadow_bindings(receiver),
            );
            for screen in [
                Screen::Ambient,
                Screen::AmbientGather,
                Screen::Reflection,
                Screen::ReflectionGather,
                Screen::Camera,
            ] {
                // The variant byte comes from a `const fn` match over every variant, so a new
                // `Screen` fails to compile here instead of dropping out of the digest.
                push_u8(&mut bytes, screen_variant_byte(screen));
                push_binding_list(&mut bytes, screen.bindings());
            }
            for (layout_name, geometry) in [
                ("static", GeometryLayout::Static),
                ("skinned", GeometryLayout::Skinned),
            ] {
                push_u64(&mut bytes, count(layout_name.len()));
                bytes.extend_from_slice(layout_name.as_bytes());
                push_u64(&mut bytes, count(material_bindings_of(geometry).len()));
                for binding in material_bindings_of(geometry) {
                    push_resource_binding(&mut bytes, binding);
                }
            }
            artefacts.push((
                format!("binding_sets_{sampled}_receivers{}", u8::from(receiver)),
                bytes,
            ));
        }
    }
}

/// Every artefact in its fixed order, as (name, bytes to digest).
fn artefacts() -> Vec<(String, Vec<u8>)> {
    let mut artefacts = Vec::new();

    push_vertex_layout_artefacts(&mut artefacts);
    push_packed_vertex_artefacts(&mut artefacts);
    push_material_artefacts(&mut artefacts);
    push_sampler_artefacts(&mut artefacts);
    push_binding_set_artefacts(&mut artefacts);

    crate::stock_digest_context_artefacts::push_context_artefacts(&mut artefacts);
    push_key_table_artefact(&mut artefacts);
    push_program_key_artefact(&mut artefacts);
    push_celestial_artefacts(&mut artefacts);
    artefacts
}

// 7. Every stock pipeline key and the celestial sources.

/// Appends a length-prefixed UTF-8 string.
fn push_text(bytes: &mut Vec<u8>, text: &str) {
    push_u64(bytes, count(text.len()));
    bytes.extend_from_slice(text.as_bytes());
}

/// Every key of `PipelineKey::ALL` in its stable order: the key, its feature set, its fragment
/// entry point and its fragment override constants at one and four samples, as names with
/// `f64::to_bits`.
fn push_key_table_artefact(artefacts: &mut Vec<(String, Vec<u8>)>) {
    let mut bytes = Vec::new();
    push_u64(&mut bytes, count(PipelineKey::ALL.len()));
    for key in PipelineKey::ALL {
        push_pipeline_key(&mut bytes, key);
        let names: Vec<String> = key
            .features()
            .into_iter()
            .map(|feature| feature.as_str().to_owned())
            .collect();
        push_u64(&mut bytes, count(names.len()));
        for name in &names {
            push_text(&mut bytes, name);
        }
        push_text(&mut bytes, key.fragment_entry());
        for samples in [1, 4] {
            for (name, value) in key.fragment_constants(samples) {
                push_text(&mut bytes, name);
                push_u64(&mut bytes, value.to_bits());
            }
        }
    }
    artefacts.push(("pipeline_keys".to_owned(), bytes));
}

/// The program cache's key classes. A context caches one vertex stage per `GeometryLayout` and
/// one program per `(GeometryLayout, key.features())`, with caster contexts remapping the key
/// through `caster_key` first (`object/program.rs:495-507,531-548`). For each layout, caster or
/// not, and each key of `PipelineKey::ALL`, the artefact records the index of the program the
/// key shares, numbered by first occurrence, so a change that merges or splits stock programs
/// changes it.
fn push_program_key_artefact(artefacts: &mut Vec<(String, Vec<u8>)>) {
    use crate::object::program::caster_key;
    let mut bytes = Vec::new();
    for geometry in [GeometryLayout::Static, GeometryLayout::Skinned] {
        // The vertex cache key: one vertex stage per layout.
        push_u8(
            &mut bytes,
            match geometry {
                GeometryLayout::Static => 0,
                GeometryLayout::Skinned => 1,
            },
        );
        for caster in [false, true] {
            let mut programs = Vec::new();
            for key in PipelineKey::ALL {
                let key = if caster { caster_key(key) } else { key };
                let features = key.features();
                let class = programs
                    .iter()
                    .position(|known| *known == features)
                    .unwrap_or_else(|| {
                        programs.push(features);
                        programs.len() - 1
                    });
                push_u64(&mut bytes, count(class));
            }
            push_u64(&mut bytes, count(programs.len()));
        }
    }
    artefacts.push(("program_key_classes".to_owned(), bytes));
}

/// The celestial body source for every composition, with and without the anchored vertex, at
/// neutral and at a fixture lighting. Celestial contexts sit outside the object context
/// enumeration.
fn push_celestial_artefacts(artefacts: &mut Vec<(String, Vec<u8>)>) {
    use crate::sky::lighting::Composition;
    use worldrunner_render_plan::SceneCelestialLighting;
    let lightings = [
        ("neutral", SceneCelestialLighting::NEUTRAL),
        (
            "fixture",
            SceneCelestialLighting::new(500_000, 2_000_000, 3_000_000)
                .expect("the fixture lighting is in range"),
        ),
    ];
    for physical in [false, true] {
        for separate in [false, true] {
            for object_exposure in [false, true] {
                let composition = Composition {
                    physical,
                    separate,
                    object_exposure,
                };
                for anchored in [false, true] {
                    for (lighting_name, lighting) in lightings {
                        let source =
                            crate::renderer::celestial_source(composition, lighting, anchored);
                        artefacts.push((
                            format!(
                                "celestial_physical{}_separate{}_exposure{}_anchored{}_{lighting_name}",
                                u8::from(physical),
                                u8::from(separate),
                                u8::from(object_exposure),
                                u8::from(anchored),
                            ),
                            source.into_bytes(),
                        ));
                    }
                }
            }
        }
    }
}

fn hex(bytes: &[u8]) -> String {
    let mut text = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        use std::fmt::Write;
        let _ = write!(text, "{byte:02x}");
    }
    text
}

pub(crate) fn digest(bytes: &[u8]) -> String {
    hex(&Sha256::digest(bytes))
}

/// Path of the expectation file, next to this source file.
fn expectation_path() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("src")
        .join("stock_digest.expected")
}

#[test]
fn stock_artefact_digests_match_the_expectation_file() {
    let artefacts = artefacts();
    if let Some(directory) = std::env::var_os(DUMP_ENV) {
        let directory = PathBuf::from(directory);
        std::fs::create_dir_all(&directory).expect("the dump directory can be created");
        for (name, bytes) in &artefacts {
            std::fs::write(directory.join(name), bytes).expect("the dump directory is writable");
        }
    }
    let lines: Vec<String> = artefacts
        .iter()
        .map(|(name, bytes)| format!("{name} {}", digest(bytes)))
        .collect();

    let path = expectation_path();
    if std::env::var(UPDATE_ENV).is_ok() {
        std::fs::write(&path, lines.join("\n") + "\n")
            .expect("the expectation file is writable next to the source");
        return;
    }

    let recorded = std::fs::read_to_string(&path)
        .expect("run with RENDER_SCENE_UPDATE_DIGEST=1 to record the expectation file");
    let expected: Vec<&str> = recorded.lines().filter(|line| !line.is_empty()).collect();

    let mut mismatches = Vec::new();
    for (index, actual) in lines.iter().enumerate() {
        match expected.get(index) {
            Some(recorded_line) if recorded_line == actual => {}
            Some(recorded_line) => mismatches.push(format!(
                "{actual}\n  differs from recorded\n  {recorded_line}"
            )),
            None => mismatches.push(format!("{actual}\n  has no recorded counterpart")),
        }
    }
    if expected.len() > lines.len() {
        mismatches.push(format!(
            "the expectation file carries {} artefact(s) the source no longer produces",
            expected.len() - lines.len()
        ));
    }

    assert!(
        mismatches.is_empty(),
        "stock artefact digests differ; re-record with {UPDATE_ENV}=1 after reviewing the change:\n{}",
        mismatches.join("\n")
    );
}
