//! Render one image of a GLB using the stock scene pipelines.
use std::{
    collections::{HashMap, HashSet, hash_map::Entry},
    env,
    ffi::{OsStr, OsString},
    fs::File,
    io::BufWriter,
    path::Path,
};

use worldrunner::glam::{DMat4, DVec3, Mat4};
use worldrunner::gltf::{
    GltfAssetParts, GltfOptions, GltfPrimitive, GltfSpace, StockLoss, load_glb_path,
};
use worldrunner::scene::{
    camera::{CameraLens, CameraPose, CameraState, ViewConvention, Viewport, resolve},
    gpu::{
        SceneView,
        device::{DeviceRequest, GpuContext},
        offscreen::{RgbaImage, capture_scene},
    },
    plan::{
        MaterialHandle, MeshHandle, RenderScene, SceneAmbient, SceneAntiAlias, SceneCamera,
        SceneColor, SceneColorGrading, SceneDirection, SceneEffects, SceneEffectsParts,
        SceneGeometry, SceneMaterial, SceneMesh, SceneObject, SceneParts, SceneResources,
        SceneShadowCascades, SceneSky, SceneSun, SceneTransform, TextureHandle,
    },
};

type Error = Box<dyn std::error::Error>;
type PrimitiveHandles = (MeshHandle, MaterialHandle);
const SIZE: Viewport = Viewport {
    width: 960,
    height: 720,
};
const FOV_MDEG: u32 = 38_000;
const MAX_PLACEMENTS: usize = 100_000;

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
struct Selection {
    variant: Option<usize>,
    scene: Option<usize>,
}

#[cfg(test)]
fn parse_args(
    args: impl Iterator<Item = OsString>,
) -> Result<(OsString, OsString, Option<usize>), Error> {
    let (input, output, selection) = parse_options(args)?;
    Ok((input, output, selection.variant))
}

fn parse_options(
    mut args: impl Iterator<Item = OsString>,
) -> Result<(OsString, OsString, Selection), Error> {
    let usage = "usage: gltf-viewer <file.glb> <capture.png> [variant-index] [--scene N]";
    let input = args.next().ok_or(usage)?;
    let output = args.next().ok_or(usage)?;
    let mut selection = Selection::default();
    let mut next = args.next();
    if let Some(arg) = next.take_if(|arg| *arg != "--scene") {
        selection.variant = Some(parse_index(&arg, "variant")?);
        next = args.next();
    }
    if let Some(flag) = next {
        if flag != "--scene" {
            return Err(usage.into());
        }
        selection.scene = Some(parse_index(&args.next().ok_or(usage)?, "scene")?);
    }
    if args.next().is_some() {
        return Err(usage.into());
    }
    Ok((input, output, selection))
}

fn parse_index(arg: &OsStr, name: &str) -> Result<usize, Error> {
    arg.to_str()
        .filter(|s| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit()))
        .ok_or_else(|| format!("{name} index must contain only decimal digits"))?
        .parse()
        .map_err(|_| format!("{name} index is too large").into())
}

fn main() -> Result<(), Error> {
    let (input, output, selection) = parse_options(env::args_os().skip(1))?;
    let asset = load_glb_path(
        input,
        GltfOptions {
            space: GltfSpace::EngineScene,
            ..GltfOptions::default()
        },
    )?;
    let (scene, view) = prepare_selected(asset.into_parts(), selection)?;
    let context = pollster::block_on(GpuContext::request(&DeviceRequest::default()))?;
    eprintln!("Adapter: {:?}", context.adapter().get_info());
    let capture = capture_scene(&context, &scene, &view)?;
    write_png(Path::new(&output), &capture)?;
    println!(
        "Wrote {} ({}x{})",
        Path::new(&output).display(),
        SIZE.width,
        SIZE.height
    );
    Ok(())
}

#[derive(Default)]
struct Placement {
    meshes: Vec<SceneMesh>,
    materials: Vec<SceneMaterial>,
    material_indices: HashMap<Option<usize>, MaterialHandle>,
}

impl Placement {
    fn convert_meshes(
        &mut self,
        asset: &mut GltfAssetParts,
        placements: &[(usize, Mat4)],
        variant: Option<usize>,
    ) -> Result<Vec<Vec<PrimitiveHandles>>, Error> {
        let mut used = vec![false; asset.meshes.len()];
        for &(index, _) in placements {
            used[index] = true;
        }
        let mut handles = Vec::with_capacity(asset.meshes.len());
        let mut reported = HashSet::new();
        for (mesh, used) in std::mem::take(&mut asset.meshes).into_iter().zip(used) {
            let mut primitives = Vec::new();
            if used {
                for primitive in mesh.primitives {
                    primitives.push(self.convert_primitive(
                        asset,
                        primitive,
                        variant,
                        &mut reported,
                    )?);
                }
            }
            handles.push(primitives);
        }
        Ok(handles)
    }

    fn convert_primitive(
        &mut self,
        asset: &GltfAssetParts,
        primitive: GltfPrimitive,
        variant: Option<usize>,
        reported: &mut HashSet<(Option<usize>, String)>,
    ) -> Result<PrimitiveHandles, Error> {
        let index = primitive.material_for_variant(variant);
        let material = match index {
            Some(i) => &asset.materials[i],
            None => asset
                .default_material
                .as_ref()
                .ok_or("a primitive has no material and the GLB has no default material")?,
        };
        let (mesh, stock, dropped) =
            primitive.into_stock_with_losses(material, asset.white_texture)?;
        for loss in dropped {
            let description = match loss {
                StockLoss::UnrecognizedExtension { index } => {
                    material.extensions.unrecognized[index].clone()
                }
                _ => loss.to_string(),
            };
            if reported.insert((index, description.clone())) {
                eprintln!(
                    "material {:?} (index {index:?}): stock conversion: {description}",
                    material.name
                );
            }
        }
        let mesh_handle = MeshHandle::from_raw(u32::try_from(self.meshes.len())?);
        self.meshes.push(mesh);
        let material_handle = match self.material_indices.entry(index) {
            Entry::Occupied(entry) => *entry.get(),
            Entry::Vacant(entry) => {
                let handle = MaterialHandle::from_raw(u32::try_from(self.materials.len())?);
                self.materials.push(stock);
                *entry.insert(handle)
            }
        };
        Ok((mesh_handle, material_handle))
    }
}

fn scene_placements(parts: &GltfAssetParts) -> Result<Vec<(usize, Mat4)>, Error> {
    let scene = parts
        .default_scene()
        .or_else(|| (!parts.scenes().is_empty()).then_some(0));
    match scene {
        Some(scene) => collect_placements(
            parts
                .scene_mesh_placements(scene)
                .ok_or("the GLB's default scene does not exist")?,
        ),
        None => collect_placements(parts.mesh_placements()),
    }
}

fn selected_placements(
    parts: &GltfAssetParts,
    scene: Option<usize>,
) -> Result<Vec<(usize, Mat4)>, Error> {
    match scene {
        Some(index) => collect_placements(
            parts
                .scene_mesh_placements(index)
                .ok_or("the requested GLB scene does not exist")?,
        ),
        None => scene_placements(parts),
    }
}

fn collect_placements(
    placements: impl Iterator<Item = (usize, Mat4)>,
) -> Result<Vec<(usize, Mat4)>, Error> {
    // Each mesh has at least one primitive. Bound staging even before counting shared primitives.
    let mut selected = Vec::new();
    for placement in placements {
        if selected.len() == MAX_PLACEMENTS {
            return Err(placement_limit(MAX_PLACEMENTS));
        }
        selected.try_reserve(1)?;
        selected.push(placement);
    }
    Ok(selected)
}

#[cfg(test)]
fn prepare(parts: GltfAssetParts) -> Result<(RenderScene, SceneView), Error> {
    prepare_variant(parts, None)
}

#[cfg(test)]
fn prepare_variant(
    parts: GltfAssetParts,
    variant: Option<usize>,
) -> Result<(RenderScene, SceneView), Error> {
    prepare_selected(
        parts,
        Selection {
            variant,
            scene: None,
        },
    )
}

fn prepare_selected(
    mut parts: GltfAssetParts,
    selection: Selection,
) -> Result<(RenderScene, SceneView), Error> {
    let variant = selection.variant;
    if let Some(index) = variant {
        let count = parts.variants().len();
        if index >= count {
            return Err(format!(
                "GLB variant index {index} is out of range; the asset defines {count} variants"
            )
            .into());
        }
    }
    let instances = selected_placements(&parts, selection.scene)?;
    let count = placement_count(
        instances
            .iter()
            .map(|&(index, _)| parts.meshes[index].primitives.len()),
        MAX_PLACEMENTS,
    )?;
    let view = frame_asset(&parts, &instances)?;
    let mut placement = Placement::default();
    let handles = placement.convert_meshes(&mut parts, &instances, variant)?;
    let resources = stock_resources(SceneResources::new(parts.textures, placement.materials)?)?;
    let mut objects = Vec::new();
    objects.try_reserve_exact(count)?;
    for (index, world) in instances {
        let transform = SceneTransform::from_matrix(world, 1.0)?;
        objects.extend(
            handles[index]
                .iter()
                .map(|&(mesh, material)| SceneObject::new(transform, mesh, material)),
        );
    }
    let scene = RenderScene::new(SceneParts {
        resources,
        geometry: SceneGeometry::new(placement.meshes, objects)?,
        terrain: None,
        effects: Some(lighting()?),
    })?;
    Ok((scene, view))
}

// Only stock conversion's five slots can keep a GLB texture alive. Start with
// validated tables so even an unreachable malformed payload still fails.
fn stock_resources(resources: SceneResources) -> Result<SceneResources, Error> {
    let mut remap = vec![None; resources.textures().len()];
    for material in resources.materials() {
        material.try_map_stock_textures(|handle| {
            remap[handle.raw() as usize] = Some(handle);
            Ok::<_, Error>(handle)
        })?;
    }
    if remap.iter().all(Option::is_some) {
        return Ok(resources);
    }

    let (mut textures, mut materials) = resources
        .try_into_tables()
        .map_err(|_| "the viewer's GLB resource tables are shared")?;
    // Move each live entry into the next gap in source order. Handles, not
    // image indices, distinguish colour and data mips of the same image.
    let mut kept = 0;
    for (source, destination) in remap.iter_mut().enumerate() {
        if let Some(handle) = destination {
            *handle = TextureHandle::from_raw(u32::try_from(kept)?);
            textures.swap(source, kept);
            kept += 1;
        }
    }
    textures.truncate(kept);
    for material in &mut materials {
        *material = material.try_map_stock_textures(|handle| {
            remap[handle.raw() as usize].ok_or("missing stock texture mapping")
        })?;
    }
    Ok(SceneResources::new(textures, materials)?)
}

fn placement_count(counts: impl IntoIterator<Item = usize>, limit: usize) -> Result<usize, Error> {
    counts.into_iter().try_fold(0_usize, |total, count| {
        total
            .checked_add(count)
            .filter(|&n| n <= limit)
            .ok_or_else(|| placement_limit(limit))
    })
}

fn placement_limit(limit: usize) -> Error {
    format!("GLB exceeds viewer limit of {limit} primitive placements").into()
}

fn frame_asset(parts: &GltfAssetParts, placements: &[(usize, Mat4)]) -> Result<SceneView, Error> {
    let mut lo = DVec3::splat(f64::INFINITY);
    let mut hi = DVec3::splat(f64::NEG_INFINITY);
    for &(mesh, world) in placements {
        for primitive in &parts.meshes[mesh].primitives {
            let (min, max) = world_bounds(world.as_dmat4(), primitive.bounds);
            lo = lo.min(min);
            hi = hi.max(max);
        }
    }
    if !lo.is_finite() || !hi.is_finite() {
        return Err("GLB has no mesh instances with finite bounds".into());
    }
    frame(lo, hi)
}

fn world_bounds(world: DMat4, (lo, hi): ([f32; 3], [f32; 3])) -> (DVec3, DVec3) {
    let lo = DVec3::from_array(lo.map(f64::from));
    let hi = DVec3::from_array(hi.map(f64::from));
    let center = world.transform_point3((lo + hi) * 0.5);
    let half = (hi - lo) * 0.5;
    let extent = world.x_axis.truncate().abs() * half.x
        + world.y_axis.truncate().abs() * half.y
        + world.z_axis.truncate().abs() * half.z;
    ((center - extent) * 0.001, (center + extent) * 0.001)
}

fn frame(lo: DVec3, hi: DVec3) -> Result<SceneView, Error> {
    let target = (lo + hi) * 0.5;
    let radius = (hi - lo).length() * 0.5;
    if radius <= 0.0 || !radius.is_finite() {
        return Err("GLB has no finite, nonempty bounds".into());
    }
    let fov = (f64::from(FOV_MDEG) / 1000.0).to_radians();
    let direction = DVec3::new(1.0, -0.58, 0.75).normalize();
    let distance = radius * 1.12 / (fov * 0.5).sin();
    let eye = target + direction * distance;
    let resolved = resolve(&CameraState {
        pose: CameraPose {
            eye_meters: eye,
            forward: -direction,
            up: DVec3::Z,
        },
        lens: CameraLens::Perspective {
            vertical_fov_radians: fov,
            near_meters: distance - radius * 1.1,
            far_meters: distance + 3.0 * radius,
        },
        viewport: SIZE,
        convention: ViewConvention::RIGHT_HANDED,
    })?;
    let position = SceneTransform::from_matrix(Mat4::from_translation(eye.as_vec3()), 1000.0)?
        .position_millimeters;
    Ok(SceneView::from_resolved(resolved, position))
}

fn lighting() -> Result<SceneEffects, Error> {
    let white = SceneColor {
        red: 255,
        green: 255,
        blue: 255,
    };
    Ok(SceneEffects::new(SceneEffectsParts {
        water: None,
        sky: SceneSky::ProceduralHemisphere {
            zenith: white,
            horizon: white,
        },
        sun: SceneSun {
            direction: SceneDirection::new([480_000, -360_000, 800_000])?,
            irradiance_micro: 1_600_000,
        },
        ambient: SceneAmbient {
            sky_irradiance_micro: 550_000,
            ground_irradiance_micro: 220_000,
        },
        shadows: SceneShadowCascades::new(vec![10_000], 50_000)?,
        ssao: None,
        camera: SceneCamera {
            vertical_fov_millidegrees: FOV_MDEG,
            near_plane_millimeters: 10,
            far_plane_millimeters: 50_000,
        },
        grading: SceneColorGrading {
            exposure_micro: 1_000_000,
            contrast_micro: 1_000_000,
            saturation_micro: 1_000_000,
        },
        post: Vec::new(),
        anti_alias: SceneAntiAlias::Disabled,
    })?)
}

fn write_png(path: &Path, image: &RgbaImage) -> Result<(), Error> {
    let mut encoder = png::Encoder::new(
        BufWriter::new(File::create(path)?),
        image.viewport.width,
        image.viewport.height,
    );
    encoder.set_color(png::ColorType::Rgba);
    encoder.set_source_srgb(png::SrgbRenderingIntent::Perceptual);
    encoder.write_header()?.write_image_data(&image.pixels)?;
    Ok(())
}

#[cfg(test)]
#[path = "gltf-viewer/emission.rs"]
mod emission;

#[cfg(test)]
#[path = "gltf-viewer/instancing.rs"]
mod instancing;

#[cfg(test)]
#[path = "gltf-viewer/scenes.rs"]
mod scenes;

#[cfg(test)]
#[path = "gltf-viewer/sharing.rs"]
mod sharing;

#[cfg(test)]
#[path = "gltf-viewer/variants.rs"]
mod variants;

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::Value;
    use worldrunner::glam::DQuat;

    #[test]
    fn viewer_places_and_frames_only_default_scene_descendants() {
        // The viewer loads in engine scene space, so the test does too.
        let asset = worldrunner::gltf::load_glb(
            include_bytes!("gltf-viewer/default-scene.glb"),
            engine_options(),
        )
        .unwrap();
        assert_eq!(asset.instances().count(), 3);
        let parts = asset.into_parts();
        assert_eq!(parts.default_scene(), Some(1));
        assert_eq!(parts.scenes().len(), 2);
        let selected = scene_placements(&parts).unwrap();
        assert_eq!(selected.len(), 1);
        // Authored translation [2, 0, 0] becomes 2000 engine-scene millimetres
        // along +X; the node world matrix already carries that translation.
        assert_eq!(
            selected[0].1.w_axis.truncate(),
            worldrunner::glam::Vec3::X * 2000.0
        );
        let (scene, _) = prepare(parts).unwrap();
        assert_eq!(scene.geometry().objects().len(), 1);
        let object = &scene.geometry().objects()[0];
        assert_eq!(object.transform().position_millimeters, [2_000, 0, 0]);
        assert_eq!(
            object.transform().basis_millionths,
            [[1_000_000, 0, 0], [0, 1_000_000, 0], [0, 0, 1_000_000]]
        );
    }

    #[test]
    fn viewer_places_a_mirrored_rotated_nonuniform_node() {
        let bytes = edit_fixture(|doc| {
            let lane = std::f64::consts::FRAC_1_SQRT_2;
            doc["nodes"][2]["rotation"] = serde_json::json!([0, 0, lane, lane]);
            doc["nodes"][2]["scale"] = serde_json::json!([-2, 3, 4]);
        });
        let asset = worldrunner::gltf::load_glb(&bytes, engine_options()).unwrap();
        let (scene, _) = prepare(asset.into_parts()).unwrap();
        assert_eq!(scene.geometry().objects().len(), 1);
        let transform = scene.geometry().objects()[0].transform();
        assert_eq!(transform.position_millimeters, [2_000, 0, 0]);
        // Authored X maps to -2Y and Y maps to -3X after the rotation.
        // The engine represents those axes as X and Z, with -Y for authored Z.
        assert_eq!(
            transform.basis_millionths,
            [[0, 0, -2_000_000], [0, 4_000_000, 0], [-3_000_000, 0, 0]]
        );
    }

    #[test]
    fn viewer_falls_back_to_first_scene_then_to_every_node() {
        // No `scene` key: the first scene's descendants are placed.
        let bytes = edit_scene_fixture(false);
        let asset = worldrunner::gltf::load_glb(&bytes, engine_options()).unwrap();
        let parts = asset.into_parts();
        assert_eq!(parts.default_scene(), None);
        assert_eq!(translations(&parts), [4_000.0]);

        // No scenes at all: every mesh node is placed (nodes 1, 2 and 3).
        let bytes = edit_scene_fixture(true);
        let asset = worldrunner::gltf::load_glb(&bytes, engine_options()).unwrap();
        let parts = asset.into_parts();
        assert!(parts.scenes().is_empty());
        assert_eq!(translations(&parts), [4_000.0, 2_000.0, 8_000.0]);
    }

    pub(super) fn engine_options() -> GltfOptions {
        GltfOptions {
            space: GltfSpace::EngineScene,
            ..GltfOptions::default()
        }
    }

    fn translations(parts: &GltfAssetParts) -> Vec<f32> {
        scene_placements(parts)
            .unwrap()
            .into_iter()
            .map(|(_, world)| world.w_axis.x)
            .collect()
    }

    fn edit_scene_fixture(remove_scenes: bool) -> Vec<u8> {
        edit_fixture(|doc| {
            let doc = doc.as_object_mut().unwrap();
            doc.remove("scene");
            if remove_scenes {
                doc.remove("scenes");
            }
        })
    }

    fn edit_fixture(edit: impl FnOnce(&mut Value)) -> Vec<u8> {
        extend_fixture(&[], edit)
    }

    pub(super) fn extend_fixture(extra: &[u8], edit: impl FnOnce(&mut Value)) -> Vec<u8> {
        let bytes = include_bytes!("gltf-viewer/default-scene.glb");
        let json_len = u32::from_le_bytes(bytes[12..16].try_into().unwrap()) as usize;
        let mut doc: Value = serde_json::from_slice(&bytes[20..20 + json_len]).unwrap();
        edit(&mut doc);
        let mut json = serde_json::to_vec(&doc).unwrap();
        let old_bin = &bytes[28 + json_len..];
        let bin_len = (old_bin.len() + extra.len() + 3) & !3;
        let json_len = (json.len() + 3) & !3;
        json.resize(json_len, b' ');
        let total = 12 + 8 + json_len + 8 + bin_len;
        let mut glb = Vec::with_capacity(total);
        glb.extend_from_slice(&0x4654_6c67_u32.to_le_bytes());
        glb.extend_from_slice(&2_u32.to_le_bytes());
        glb.extend_from_slice(&(total as u32).to_le_bytes());
        glb.extend_from_slice(&(json_len as u32).to_le_bytes());
        glb.extend_from_slice(&0x4e4f_534a_u32.to_le_bytes());
        glb.extend_from_slice(&json);
        glb.extend_from_slice(&u32::try_from(bin_len).unwrap().to_le_bytes());
        glb.extend_from_slice(b"BIN\0");
        glb.extend_from_slice(old_bin);
        glb.extend_from_slice(extra);
        glb.resize(total, 0);
        glb
    }

    #[test]
    fn shared_mesh_placements_are_counted_for_every_instance() {
        assert_eq!(placement_count([2, 2, 2], 6).unwrap(), 6);
        assert!(placement_count([2, 2, 2], 5).is_err());
        assert!(placement_count([usize::MAX, 1], usize::MAX).is_err());
    }

    #[test]
    fn transformed_primitive_bounds_cover_all_corners() {
        let world = DMat4::from_scale_rotation_translation(
            DVec3::new(-2.0, 1.0, 4.0),
            DQuat::from_rotation_z(0.7),
            DVec3::new(10.0, -3.0, 7.0),
        );
        let (lo, hi) = world_bounds(world, ([-1.0, -2.0, -3.0], [2.0, 4.0, 3.0]));
        let mut expected_lo = DVec3::splat(f64::INFINITY);
        let mut expected_hi = DVec3::splat(f64::NEG_INFINITY);
        for x in [-1.0, 2.0] {
            for y in [-2.0, 4.0] {
                for z in [-3.0, 3.0] {
                    let p = world.transform_point3(DVec3::new(x, y, z)) * 0.001;
                    expected_lo = expected_lo.min(p);
                    expected_hi = expected_hi.max(p);
                }
            }
        }
        assert!(lo.abs_diff_eq(expected_lo, 1e-12));
        assert!(hi.abs_diff_eq(expected_hi, 1e-12));
    }
}
