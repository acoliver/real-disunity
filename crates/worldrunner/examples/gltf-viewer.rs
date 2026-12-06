//! Render one image of a GLB using the stock scene pipelines.
use std::{
    collections::{HashMap, HashSet, hash_map::Entry},
    env,
    fs::File,
    io::BufWriter,
    path::Path,
};

use worldrunner::glam::{DMat4, DVec3, Mat4};
use worldrunner::gltf::{GltfAsset, GltfAssetParts, GltfOptions, GltfSpace, load_glb_path};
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
        SceneShadowCascades, SceneSky, SceneSun, SceneTransform,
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

fn main() -> Result<(), Error> {
    let mut args = env::args_os().skip(1);
    let input = args
        .next()
        .ok_or("usage: gltf-viewer <file.glb> <capture.png>")?;
    let output = args
        .next()
        .ok_or("usage: gltf-viewer <file.glb> <capture.png>")?;
    if args.next().is_some() {
        return Err("usage: gltf-viewer <file.glb> <capture.png>".into());
    }
    let asset = load_glb_path(
        input,
        GltfOptions {
            space: GltfSpace::EngineScene,
            ..GltfOptions::default()
        },
    )?;
    let (scene, view) = prepare(asset)?;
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
                    let index = primitive.material;
                    let material = match index {
                        Some(i) => &asset.materials[i],
                        None => asset
                            .default_material
                            .as_ref()
                            .expect("primitive has a material"),
                    };
                    let (mesh, stock, dropped) =
                        primitive.into_stock_with_losses(material, asset.white_texture)?;
                    for name in dropped {
                        if reported.insert((index, name)) {
                            eprintln!(
                                "material {:?} (index {index:?}): stock viewer omits {name}",
                                material.name
                            );
                        }
                    }
                    let mesh_handle = MeshHandle::from_raw(u32::try_from(self.meshes.len())?);
                    self.meshes.push(mesh);
                    let material_handle = match self.material_indices.entry(index) {
                        Entry::Occupied(entry) => *entry.get(),
                        Entry::Vacant(entry) => {
                            let handle =
                                MaterialHandle::from_raw(u32::try_from(self.materials.len())?);
                            self.materials.push(stock);
                            *entry.insert(handle)
                        }
                    };
                    primitives.push((mesh_handle, material_handle));
                }
            }
            handles.push(primitives);
        }
        Ok(handles)
    }
}

fn scene_placements(asset: &GltfAsset) -> Result<Vec<(usize, Mat4)>, Error> {
    let selected = asset
        .default_scene()
        .or_else(|| (!asset.scenes().is_empty()).then_some(0));
    let (scene_nodes, all_nodes) = match selected {
        Some(scene) => (asset.scene_nodes(scene), 0..0),
        None => (None, 0..asset.nodes().len()),
    };
    scene_nodes
        .into_iter()
        .flatten()
        .chain(all_nodes)
        .filter_map(|index| {
            asset.nodes().get(index)?.mesh.map(|mesh| {
                asset
                    .world_transform(index)
                    .map(|world| (mesh, world))
                    .ok_or("missing node transform".into())
            })
        })
        .collect()
}

fn prepare(asset: GltfAsset) -> Result<(RenderScene, SceneView), Error> {
    let instances = scene_placements(&asset)?;
    let count = placement_count(
        instances
            .iter()
            .map(|&(index, _)| asset.meshes()[index].primitives.len()),
        MAX_PLACEMENTS,
    )?;
    let view = frame_asset(&asset, &instances)?;
    let mut parts = asset.into_parts();
    let mut placement = Placement::default();
    let handles = placement.convert_meshes(&mut parts, &instances)?;
    let mut objects = Vec::with_capacity(count);
    for (index, world) in instances {
        let transform = SceneTransform::from_matrix(world, 1.0)?;
        objects.extend(
            handles[index]
                .iter()
                .map(|&(mesh, material)| SceneObject::new(transform, mesh, material)),
        );
    }
    let scene = RenderScene::new(SceneParts {
        resources: SceneResources::new(parts.textures, placement.materials)?,
        geometry: SceneGeometry::new(placement.meshes, objects)?,
        terrain: None,
        effects: Some(lighting()?),
    })?;
    Ok((scene, view))
}

fn placement_count(counts: impl IntoIterator<Item = usize>, limit: usize) -> Result<usize, Error> {
    counts.into_iter().try_fold(0_usize, |total, count| {
        total
            .checked_add(count)
            .filter(|&n| n <= limit)
            .ok_or_else(|| {
                format!("GLB exceeds viewer limit of {limit} primitive placements").into()
            })
    })
}

fn frame_asset(asset: &GltfAsset, placements: &[(usize, Mat4)]) -> Result<SceneView, Error> {
    let mut lo = DVec3::splat(f64::INFINITY);
    let mut hi = DVec3::splat(f64::NEG_INFINITY);
    for &(mesh, world) in placements {
        for primitive in &asset.meshes()[mesh].primitives {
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
mod tests {
    use super::*;
    use worldrunner::glam::DQuat;

    #[test]
    fn viewer_places_and_frames_only_default_scene_descendants() {
        let asset = worldrunner::gltf::load_glb(
            include_bytes!("gltf-viewer/default-scene.glb"),
            GltfOptions::default(),
        )
        .unwrap();
        assert_eq!(asset.instances().count(), 3);
        let selected = scene_placements(&asset).unwrap();
        assert_eq!(selected.len(), 1);
        assert_eq!(
            selected[0].1.w_axis.truncate(),
            worldrunner::glam::Vec3::X * 2.0
        );
        let (scene, _) = prepare(asset).unwrap();
        assert_eq!(scene.geometry().objects().len(), 1);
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
