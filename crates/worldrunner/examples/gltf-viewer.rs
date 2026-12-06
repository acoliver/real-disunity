//! Render one image of a GLB using the stock scene pipelines.
use std::{collections::HashMap, env, fs::File, io::BufWriter, path::Path};

use worldrunner::glam::{DVec3, Mat4};
use worldrunner::gltf::{
    GltfAsset, GltfMaterial, GltfOptions, GltfPrimitive, GltfSpace, load_glb_path,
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
        SceneShadowCascades, SceneSky, SceneSun, SceneTransform,
    },
};

type Error = Box<dyn std::error::Error>;
const SIZE: Viewport = Viewport {
    width: 960,
    height: 720,
};
const FOV_MDEG: u32 = 38_000;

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
    let (scene, view) = prepare(&asset)?;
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
    objects: Vec<SceneObject>,
    mesh_indices: HashMap<*const GltfPrimitive, MeshHandle>,
    material_indices: HashMap<Option<usize>, MaterialHandle>,
}

impl Placement {
    fn append(
        &mut self,
        world: Mat4,
        primitive: &GltfPrimitive,
        material: &GltfMaterial,
    ) -> Result<(), Error> {
        let mesh = *self
            .mesh_indices
            .entry(std::ptr::from_ref(primitive))
            .or_insert_with(|| {
                let handle = MeshHandle::from_raw(
                    u32::try_from(self.meshes.len()).expect("mesh indices fit u32"),
                );
                self.meshes.push(primitive.mesh.clone());
                handle
            });
        let mapped = material
            .scene_material
            .ok_or_else(|| format!("stock scene cannot draw blend material {:?}", material.name))?;
        let material = *self
            .material_indices
            .entry(primitive.material)
            .or_insert_with(|| {
                let handle = MaterialHandle::from_raw(
                    u32::try_from(self.materials.len()).expect("material indices fit u32"),
                );
                self.materials.push(mapped);
                handle
            });
        self.objects.push(SceneObject::new(
            SceneTransform::from_matrix(world, 1.0)?,
            mesh,
            material,
        ));
        Ok(())
    }
}

fn prepare(asset: &GltfAsset) -> Result<(RenderScene, SceneView), Error> {
    let mut placement = Placement::default();
    let mut lo = DVec3::splat(f64::INFINITY);
    let mut hi = DVec3::splat(f64::NEG_INFINITY);
    for (world, primitive, material) in asset.instances() {
        placement.append(world, primitive, material)?;
        let world = world.as_dmat4();
        for &point in &primitive.positions {
            let point = world.transform_point3(DVec3::from_array(point.map(f64::from))) * 0.001;
            lo = lo.min(point);
            hi = hi.max(point);
        }
    }
    if placement.objects.is_empty() {
        return Err("GLB has no mesh instances".into());
    }
    let view = frame(lo, hi)?;
    let scene = RenderScene::new(SceneParts {
        resources: SceneResources::new(asset.textures().to_vec(), placement.materials)?,
        geometry: SceneGeometry::new(placement.meshes, placement.objects)?,
        terrain: None,
        effects: Some(lighting()?),
    })?;
    Ok((scene, view))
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
