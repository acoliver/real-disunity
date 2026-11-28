//! The deferred terrain game's lighting program: a fullscreen pass that lights each pixel from
//! the game's G-buffer with the engine's lighting WGSL, unshadowed or shadowed by the stock
//! cascades.
use super::common::{texture_binding, uniform_binding};
use std::sync::Arc;
use worldrunner_render_program::binding::{
    BindingAddress, BindingSource, EngineSemantic, ResourceBinding, ResourceKind, ResourceLayout,
};
use worldrunner_render_program::module::{
    StageDeclarations, StageKind, StageModule, StageProgram, StageSource,
};
use worldrunner_render_program::runtime::{GraphicsProgram, ProgramRuntime};
use worldrunner_render_scene::compositor::FrameCamera;
use worldrunner_render_scene::shader::{SCENE_LIGHTING_WGSL, scene_shadowed_lighting_source};
use worldrunner_render_scene::wgpu;

/// The G-buffer targets the lighting pass samples, with the binding of each: albedo with
/// roughness, the shading normal with metalness, the normal of the triangle the pixel lies on,
/// and the scene position, whose `w` is one where the terrain covers the pixel.
pub(super) const READS: [(&str, u32); 4] = [
    ("terrain.albedo", 1),
    ("terrain.normal", 2),
    ("terrain.facet", 3),
    ("terrain.position", 4),
];

/// Appended to the engine's lighting WGSL, which declares `frame` at group 0, binding 0.
/// `RECEIVER` is where a shadowed pass sets the receivers' displacements.
const DEFERRED_WGSL: &str = "
@group(0) @binding(1) var albedo_map: texture_2d<f32>;
@group(0) @binding(2) var normal_map: texture_2d<f32>;
@group(0) @binding(3) var facet_map: texture_2d<f32>;
@group(0) @binding(4) var position_map: texture_2d<f32>;
@vertex fn vs_deferred(@builtin(vertex_index) i: u32) -> @builtin(position) vec4<f32> {
    let corner = vec2<f32>(f32((i << 1u) & 2u), f32(i & 2u));
    return vec4<f32>(corner * 2.0 - 1.0, 0.0, 1.0);
}
@fragment fn fs_deferred(@builtin(position) p: vec4<f32>) -> @location(0) vec4<f32> {
    let texel = vec2<i32>(p.xy);
    // The interpolated scene position the forward pass lights, stored at full precision. A
    // position rebuilt from the depth through the inverse view-projection rounds differently
    // and moved 25 pixels of the shadowed ridge by one code.
    let covered = textureLoad(position_map, texel, 0);
    if covered.w == 0.0 {
        discard;
    }
    let position = covered.xyz;
    let albedo_roughness = textureLoad(albedo_map, texel, 0);
    // Stored at full precision after the G-buffer normalized them, as the forward pass uses them.
    let normal_metalness = textureLoad(normal_map, texel, 0);
    let normal = normal_metalness.xyz;
    let facet = textureLoad(facet_map, texel, 0).xyz;
    RECEIVER
    let lighting = scene_surface_lighting(
        position, normal, albedo_roughness.rgb,
        vec3<f32>(albedo_roughness.a, normal_metalness.a, 1.0), DIELECTRIC_F0,
    );
    return vec4<f32>(apply_exposure(apply_height_fog(lighting.color, position)), 1.0);
}";

/// The receivers' displacements to the next pixel along x and y on the triangle the pixel lies
/// on, from the pixel centre and the reciprocal of its clip `w`, as the stock terrain sets them.
const RECEIVER_WGSL: &str = "let clip = frame.view_projection * vec4<f32>(position, 1.0);
    let fragment = vec4<f32>(p.xy, clip.z / clip.w, 1.0 / clip.w);
    scene_receiver_dx = scene_receiver_displacement(fragment, vec2<f32>(1.0, 0.0), facet);
    scene_receiver_dy = scene_receiver_displacement(fragment, vec2<f32>(0.0, 1.0), facet);";

fn source(shadowed: bool) -> String {
    if shadowed {
        let body = DEFERRED_WGSL.replace("RECEIVER", RECEIVER_WGSL);
        format!("{}\n{body}", scene_shadowed_lighting_source())
    } else {
        // The facet is read so the binding is used; only the shadowed receivers need it.
        let body = DEFERRED_WGSL.replace("RECEIVER", "_ = facet;");
        format!("{SCENE_LIGHTING_WGSL}\n{body}")
    }
}

fn binding(at: (u32, u32), name: &str, kind: ResourceKind) -> ResourceBinding {
    ResourceBinding {
        at: BindingAddress {
            set: at.0,
            binding: at.1,
        },
        source: BindingSource::Engine(EngineSemantic::named(name)),
        visibility: wgpu::ShaderStages::FRAGMENT,
        kind,
    }
}

/// The lighting program's bindings and the semantic each is sourced from: the frame uniform,
/// the G-buffer, and the stock cascades at group 2 when the program is shadowed.
fn declarations(shadowed: bool) -> StageDeclarations {
    let mut resources = vec![uniform_binding(0, "scene.frame")];
    for (name, at) in READS {
        resources.push(texture_binding(
            at,
            name,
            wgpu::TextureSampleType::Float { filterable: false },
        ));
    }
    if shadowed {
        resources.extend([
            binding(
                (2, 0),
                "deferred.shadow",
                ResourceKind::Uniform { min_size: 16 },
            ),
            binding(
                (2, 1),
                "deferred.cascades",
                ResourceKind::Texture {
                    dimension: wgpu::TextureViewDimension::D2Array,
                    sample: wgpu::TextureSampleType::Depth,
                    multisampled: false,
                },
            ),
            binding(
                (2, 2),
                "deferred.compare",
                ResourceKind::Sampler(wgpu::SamplerBindingType::Comparison),
            ),
        ]);
    }
    StageDeclarations {
        resources: ResourceLayout::new(resources),
        constants: Vec::new(),
    }
}

/// The lighting program, specialized as the frame's stock surface pipelines are.
pub(super) fn program(
    runtime: &ProgramRuntime,
    camera: &FrameCamera,
    shadowed: bool,
) -> GraphicsProgram {
    let source: Arc<str> = Arc::from(source(shadowed));
    let stage = |entry: &str, kind, declarations| {
        StageProgram::new(
            StageModule {
                source: StageSource::Wgsl(source.clone()),
                entry_point: entry.to_owned(),
                kind,
            },
            declarations,
        )
        .unwrap()
    };
    let fragment = stage("fs_deferred", StageKind::Fragment, declarations(shadowed))
        .with_overrides(&camera.lighting_constants)
        .unwrap();
    runtime
        .graphics_program(
            &stage(
                "vs_deferred",
                StageKind::Vertex,
                StageDeclarations::default(),
            ),
            &fragment,
        )
        .unwrap()
}
