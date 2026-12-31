use gltf::json::{camera::Type, validation::Checked};

use super::{GltfError, GltfLimits, GltfSpace, limits::Budget};

/// A camera definition. Multiple nodes can supply different poses for it.
#[derive(Clone, Debug, PartialEq)]
pub struct GltfCamera {
    pub name: Option<String>,
    pub projection: GltfProjection,
}

/// Distances use the asset's space. Perspective field of view is in radians.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum GltfProjection {
    Perspective {
        yfov: f32,
        /// Absent when the viewport supplies the aspect ratio.
        aspect_ratio: Option<f32>,
        znear: f32,
        /// Absent for an infinite far plane.
        zfar: Option<f32>,
    },
    Orthographic {
        xmag: f32,
        ymag: f32,
        znear: f32,
        zfar: f32,
    },
}

pub(super) fn load(
    document: &gltf::Document,
    space: GltfSpace,
    limits: GltfLimits,
) -> Result<Vec<GltfCamera>, GltfError> {
    let definitions = &document.as_json().cameras;
    Budget::new("cameras", limits.max_cameras).try_collect(
        definitions.len(),
        definitions.iter().enumerate().map(|(index, camera)| {
            Ok(GltfCamera {
                name: camera.name.clone(),
                projection: projection(index, camera, space)?,
            })
        }),
    )
}

fn projection(
    index: usize,
    camera: &gltf::json::Camera,
    space: GltfSpace,
) -> Result<GltfProjection, GltfError> {
    match &camera.type_ {
        Checked::Valid(Type::Perspective) => perspective(index, camera, space),
        Checked::Valid(Type::Orthographic) => orthographic(index, camera, space),
        _ => Err(invalid(index, "type")),
    }
}

fn perspective(
    index: usize,
    camera: &gltf::json::Camera,
    space: GltfSpace,
) -> Result<GltfProjection, GltfError> {
    let source = camera
        .perspective
        .as_ref()
        .ok_or_else(|| invalid(index, "perspective"))?;
    if camera.orthographic.is_some() {
        return Err(invalid(index, "orthographic"));
    }
    if !source.yfov.is_finite() || source.yfov <= 0.0 || source.yfov >= std::f32::consts::PI {
        return Err(invalid(index, "perspective.yfov"));
    }
    if source
        .aspect_ratio
        .is_some_and(|value| !value.is_finite() || value <= 0.0)
    {
        return Err(invalid(index, "perspective.aspectRatio"));
    }
    let znear = dimension(index, "perspective.znear", source.znear, space)?;
    if znear <= 0.0 {
        return Err(invalid(index, "perspective.znear"));
    }
    let zfar = source
        .zfar
        .map(|value| dimension(index, "perspective.zfar", value, space))
        .transpose()?;
    if zfar.is_some_and(|far| far <= znear) {
        return Err(invalid(index, "perspective.zfar"));
    }
    Ok(GltfProjection::Perspective {
        yfov: source.yfov,
        aspect_ratio: source.aspect_ratio,
        znear,
        zfar,
    })
}

fn orthographic(
    index: usize,
    camera: &gltf::json::Camera,
    space: GltfSpace,
) -> Result<GltfProjection, GltfError> {
    let source = camera
        .orthographic
        .as_ref()
        .ok_or_else(|| invalid(index, "orthographic"))?;
    if camera.perspective.is_some() {
        return Err(invalid(index, "perspective"));
    }
    let xmag = dimension(index, "orthographic.xmag", source.xmag, space)?;
    let ymag = dimension(index, "orthographic.ymag", source.ymag, space)?;
    let znear = dimension(index, "orthographic.znear", source.znear, space)?;
    let zfar = dimension(index, "orthographic.zfar", source.zfar, space)?;
    if xmag == 0.0 {
        return Err(invalid(index, "orthographic.xmag"));
    }
    if ymag == 0.0 {
        return Err(invalid(index, "orthographic.ymag"));
    }
    if znear < 0.0 {
        return Err(invalid(index, "orthographic.znear"));
    }
    if zfar <= znear {
        return Err(invalid(index, "orthographic.zfar"));
    }
    Ok(GltfProjection::Orthographic {
        xmag,
        ymag,
        znear,
        zfar,
    })
}

fn dimension(
    index: usize,
    field: &'static str,
    value: f32,
    space: GltfSpace,
) -> Result<f32, GltfError> {
    let converted = match space {
        GltfSpace::Authored => value,
        GltfSpace::EngineScene => value * 1000.0,
    };
    if value.is_finite() && converted.is_finite() {
        Ok(converted)
    } else {
        Err(invalid(index, field))
    }
}

fn invalid(index: usize, field: &'static str) -> GltfError {
    GltfError::Invalid(format!("camera {index} has invalid {field}"))
}
