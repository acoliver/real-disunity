use num_traits::ToPrimitive;
use serde_json::Value;

use super::{GltfError, GltfLimits, GltfSpace, limits::Budget};

/// A punctual light authored by `KHR_lights_punctual`.
#[derive(Clone, Debug, PartialEq)]
pub struct GltfLight {
    /// Optional authored name.
    pub name: Option<String>,
    /// Linear RGB colour.
    pub color: [f32; 3],
    /// Illuminance in lux for directional lights, intensity in candela otherwise.
    pub intensity: f32,
    /// Optional positive range, converted to scene units when requested.
    pub range: Option<f32>,
    /// The punctual light's distribution kind.
    pub kind: GltfLightKind,
}

/// Distribution kind for a [`GltfLight`].
#[derive(Clone, Debug, PartialEq)]
pub enum GltfLightKind {
    /// Light emitted in a single direction.
    Directional,
    /// Light emitted in all directions from a point.
    Point,
    /// Light emitted within a cone.
    Spot {
        /// Inner cone angle in radians.
        inner_cone_angle: f32,
        /// Outer cone angle in radians.
        outer_cone_angle: f32,
    },
}

pub(super) const EXT: &str = "KHR_lights_punctual";

pub(super) fn load(
    root: &Value,
    space: GltfSpace,
    limits: GltfLimits,
) -> Result<Vec<GltfLight>, GltfError> {
    // shapes::validate already checked the extension map and its payloads.
    let Some(extension) = root["extensions"].get(EXT) else {
        return Ok(Vec::new());
    };
    let definitions = extension
        .get("lights")
        .and_then(Value::as_array)
        .filter(|definitions| !definitions.is_empty())
        .ok_or_else(|| GltfError::invalid("KHR_lights_punctual lights must be a nonempty array"))?;
    let budget = Budget::new("lights", limits.max_lights);
    budget.try_collect(
        definitions.len(),
        definitions
            .iter()
            .enumerate()
            .map(|(index, definition)| parse_light(definition, index, space)),
    )
}

pub(super) fn binding(
    extension: Option<&Value>,
    index: usize,
    light_count: usize,
) -> Result<Option<usize>, GltfError> {
    let Some(extension) = extension else {
        return Ok(None);
    };
    let light = extension
        .get("light")
        .and_then(Value::as_u64)
        .and_then(|value| usize::try_from(value).ok())
        .filter(|&value| value < light_count)
        .ok_or_else(|| GltfError::Invalid(format!("node {index} has invalid light index")))?;
    Ok(Some(light))
}

fn parse_light(value: &Value, index: usize, space: GltfSpace) -> Result<GltfLight, GltfError> {
    let Some(object) = value.as_object() else {
        return Err(invalid_light(index, "record"));
    };
    let field = |name: &str| object.get(name);
    let kind = match field("type").and_then(Value::as_str) {
        Some("directional") => GltfLightKind::Directional,
        Some("point") => GltfLightKind::Point,
        Some("spot") => parse_spot(field("spot"), index)?,
        _ => return Err(invalid_light(index, "type")),
    };
    let color = parse_color(field("color"), index)?;
    let intensity_value = optional_number(field("intensity"), 1.0, index, "intensity")?;
    if intensity_value < 0.0 {
        return Err(invalid_light(index, "intensity"));
    }
    let intensity = finite_f32(intensity_value, index, "intensity")?;
    let range = field("range")
        .map(|value| parse_range(value, index, space))
        .transpose()?;
    let name = field("name")
        .map(|value| {
            value
                .as_str()
                .map(str::to_owned)
                .ok_or_else(|| invalid_light(index, "name"))
        })
        .transpose()?;
    Ok(GltfLight {
        name,
        color,
        intensity,
        range,
        kind,
    })
}

fn parse_range(value: &Value, index: usize, space: GltfSpace) -> Result<f32, GltfError> {
    let metres = number(value, index, "range")?;
    let range = match space {
        GltfSpace::Authored => metres,
        GltfSpace::EngineScene => metres * 1000.0,
    };
    let range = finite_f32(range, index, "range")?;
    if range <= 0.0 {
        return Err(invalid_light(index, "range"));
    }
    Ok(range)
}

fn parse_color(value: Option<&Value>, index: usize) -> Result<[f32; 3], GltfError> {
    let Some(value) = value else {
        return Ok([1.0; 3]);
    };
    let Some(values) = value.as_array().filter(|values| values.len() == 3) else {
        return Err(invalid_light(index, "color"));
    };
    let mut color = [0.0; 3];
    for (lane, value) in color.iter_mut().zip(values) {
        let component = number(value, index, "color")?;
        if !(0.0..=1.0).contains(&component) {
            return Err(invalid_light(index, "color"));
        }
        *lane = finite_f32(component, index, "color")?;
    }
    Ok(color)
}

fn parse_spot(value: Option<&Value>, index: usize) -> Result<GltfLightKind, GltfError> {
    let Some(spot) = value.filter(|spot| spot.is_object()) else {
        return Err(invalid_light(index, "spot"));
    };
    let inner_value = optional_number(spot.get("innerConeAngle"), 0.0, index, "innerConeAngle")?;
    let outer_value = optional_number(
        spot.get("outerConeAngle"),
        std::f64::consts::FRAC_PI_4,
        index,
        "outerConeAngle",
    )?;
    if inner_value < 0.0 {
        return Err(invalid_light(index, "innerConeAngle"));
    }
    if outer_value <= inner_value || outer_value > std::f64::consts::FRAC_PI_2 {
        return Err(invalid_light(index, "outerConeAngle"));
    }
    let inner_cone_angle = finite_f32(inner_value, index, "innerConeAngle")?;
    let outer_cone_angle = finite_f32(outer_value, index, "outerConeAngle")?;
    if inner_cone_angle >= outer_cone_angle {
        return Err(invalid_light(index, "outerConeAngle"));
    }
    Ok(GltfLightKind::Spot {
        inner_cone_angle,
        outer_cone_angle,
    })
}

fn optional_number(
    value: Option<&Value>,
    default: f64,
    index: usize,
    field: &'static str,
) -> Result<f64, GltfError> {
    value.map_or(Ok(default), |value| number(value, index, field))
}

fn number(value: &Value, index: usize, field: &'static str) -> Result<f64, GltfError> {
    value
        .as_f64()
        .filter(|number| number.is_finite())
        .ok_or_else(|| invalid_light(index, field))
}

fn finite_f32(value: f64, index: usize, field: &'static str) -> Result<f32, GltfError> {
    value
        .to_f32()
        .filter(|number| number.is_finite())
        .ok_or_else(|| invalid_light(index, field))
}

fn invalid_light(index: usize, field: &'static str) -> GltfError {
    GltfError::Invalid(format!("light {index} has invalid {field}"))
}
