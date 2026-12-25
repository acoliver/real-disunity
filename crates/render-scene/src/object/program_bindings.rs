use super::{CONTACT_HEADER_BYTES, PREVIOUS_FRAME_BYTES};
use crate::object::layout::GeometryLayout;
use crate::object::skin_source::PALETTE_BINDING;
use crate::pipeline::MATERIAL_UNIFORM_BYTES;
use crate::skinning::PALETTE_ENTRY_BYTES;
use crate::terrain::program::{declare, filtering, float, frame_bindings, read_only};
use wgpu::ShaderStages;
use worldrunner_render_program::binding::{
    BindingAddress, ResourceBinding, ResourceKind, ResourceLayout,
};

/// The engine semantics the material's bindings are filled from.
pub(crate) mod semantic {
    pub(crate) const MATERIAL: &str = "object.material";
    pub(crate) const ALBEDO: &str = "object.albedo";
    pub(crate) const NORMAL: &str = "object.normal";
    pub(crate) const ROUGH_METAL: &str = "object.rough_metal";
    pub(crate) const AMBIENT_OCCLUSION: &str = "object.ambient_occlusion";
    pub(crate) const SELF_ILLUMINATION: &str = "object.self_illumination";
    pub(crate) const SAMPLER: &str = "object.sampler";
    pub(crate) const CONTACT_HEIGHTS: &str = "object.contact_heights";
    pub(crate) const IMPOSTOR_DEPTH: &str = "object.impostor_depth";
    pub(crate) const IMPOSTOR_BORDERS: &str = "object.impostor_borders";
    pub(crate) const WIND_FIELD: &str = "object.wind_field";
    /// The scene palette, bound in the programs of skinned geometry only.
    pub(crate) const SKIN_PALETTE: &str = "object.skin_palette";
    pub(crate) const DECLARED_UNPACK: &str = "scene.declared_unpack";
    pub(crate) const INSTANCE_DATA: &str = "scene.instance_data";
    /// Declared by the frame set in the contexts that write the object-motion residual.
    pub(crate) const PREVIOUS_FRAME: &str = "scene.previous_frame";
}

/// The bindings of the object's own set, the set 1 the material owns. Only the fragment stage
/// reads the surface maps and the relief depth; the vertex stage reads the impostor borders and
/// the wind field, and both read the material block, the sampler and the contact heights.
fn material_bindings() -> Vec<ResourceBinding> {
    use wgpu::TextureViewDimension::D2;
    let (fragment, vertex, both) = (
        ShaderStages::FRAGMENT,
        ShaderStages::VERTEX,
        ShaderStages::VERTEX_FRAGMENT,
    );
    let mut bindings = vec![declare(
        BindingAddress { set: 1, binding: 0 },
        semantic::MATERIAL,
        both,
        ResourceKind::Uniform {
            min_size: MATERIAL_UNIFORM_BYTES as u64,
        },
    )];
    for (binding, name) in [
        (1, semantic::ALBEDO),
        (2, semantic::NORMAL),
        (3, semantic::ROUGH_METAL),
        (4, semantic::AMBIENT_OCCLUSION),
        (5, semantic::SELF_ILLUMINATION),
    ] {
        bindings.push(declare(
            BindingAddress { set: 1, binding },
            name,
            fragment,
            float(D2),
        ));
    }
    bindings.push(declare(
        BindingAddress { set: 1, binding: 6 },
        semantic::SAMPLER,
        both,
        filtering(),
    ));
    bindings.push(declare(
        BindingAddress { set: 1, binding: 7 },
        semantic::CONTACT_HEIGHTS,
        both,
        read_only(CONTACT_HEADER_BYTES),
    ));
    bindings.push(declare(
        BindingAddress { set: 1, binding: 8 },
        semantic::IMPOSTOR_DEPTH,
        fragment,
        float(D2),
    ));
    bindings.push(declare(
        BindingAddress { set: 1, binding: 9 },
        semantic::IMPOSTOR_BORDERS,
        vertex,
        float(D2),
    ));
    bindings.push(declare(
        BindingAddress {
            set: 1,
            binding: 10,
        },
        semantic::WIND_FIELD,
        vertex,
        float(D2),
    ));
    bindings
}

/// The bindings of the material set of `geometry`: the static ones, and for skinned geometry
/// the scene palette, which only the vertex stage reads.
pub(crate) fn material_bindings_of(geometry: GeometryLayout) -> Vec<ResourceBinding> {
    let mut bindings = material_bindings();
    if geometry.is_skinned() {
        bindings.push(declare(
            BindingAddress {
                set: 1,
                binding: PALETTE_BINDING,
            },
            semantic::SKIN_PALETTE,
            ShaderStages::VERTEX,
            read_only(PALETTE_ENTRY_BYTES),
        ));
    }
    bindings
}

/// What the shader reads from the frame group, set 0: terrain's bindings and the previous-frame
/// block that the velocity contexts' vertex stage reads.
pub(super) fn object_frame_bindings(limits: &wgpu::Limits, source: &str) -> ResourceLayout {
    let mut bindings = frame_bindings(limits, source).bindings;
    bindings.push(declare(
        BindingAddress { set: 0, binding: 6 },
        semantic::PREVIOUS_FRAME,
        ShaderStages::VERTEX_FRAGMENT,
        ResourceKind::Uniform {
            min_size: PREVIOUS_FRAME_BYTES,
        },
    ));
    ResourceLayout::new(bindings)
}
