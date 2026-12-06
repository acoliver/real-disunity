//! A built player's Simple sprite renderer and its typed asset references.

use std::path::Path;

use worldrunner_unity_serialized::{
    ClassId, SerializedError, graphics::SpriteRenderer, object::PPtr,
};

use super::PlanSource;
use crate::{
    PlayerError,
    components::RendererMaterial,
    plan::{PlanComponent, PlanSpriteMaterial},
    player_shader_refs::class_of,
};

pub(super) fn plan_sprite_renderer(
    src: &mut impl PlanSource,
    path: &Path,
    owner: &str,
    component: PPtr,
    differences: &mut Vec<String>,
) -> PlanComponent {
    let planned = src
        .files()
        .local(path, component)
        .and_then(|file| file.decode(component.path_id))
        .map_err(|error| match error {
            PlayerError::Serialized {
                source: SerializedError::Truncated { .. },
                ..
            } => format!("layout is truncated: {error}"),
            _ => format!("layout does not decode: {error}"),
        })
        .and_then(|value| simple_renderer(src, path, &value));
    planned.unwrap_or_else(|reason| {
        differences.push(format!("{owner}: SpriteRenderer {reason}"));
        PlanComponent::Unsupported {
            class: ClassId::SPRITE_RENDERER.to_string(),
        }
    })
}

fn simple_renderer(
    src: &mut impl PlanSource,
    path: &Path,
    value: &SpriteRenderer,
) -> Result<PlanComponent, String> {
    if value.draw_mode != 0 {
        return Err(format!(
            "draw mode {} is unsupported; use Simple",
            value.draw_mode
        ));
    }
    let base = &value.renderer;
    let slot = match base.materials.as_slice() {
        [] => None,
        [slot] => Some(*slot),
        slots => {
            return Err(format!(
                "has {} material slots; at most one is supported",
                slots.len()
            ));
        }
    };
    let material = slot
        .filter(|pptr| !pptr.is_null())
        .map(|pptr| typed_asset(src, path, pptr, ClassId::MATERIAL).map(PlanSpriteMaterial::Asset))
        .transpose()
        .map_err(|reason| format!("material slot 0 {reason}"))?
        .unwrap_or(PlanSpriteMaterial::Builtin(
            RendererMaterial::SpritesDefault,
        ));
    let sprite_asset = (!value.sprite.is_null())
        .then(|| typed_asset(src, path, value.sprite, ClassId::SPRITE))
        .transpose()
        .map_err(|reason| format!("sprite {reason}"))?;
    Ok(PlanComponent::SpriteRenderer {
        enabled: base.enabled,
        sorting_order: base.sorting_order.into(),
        sorting_layer_id: Some(base.sorting_layer_id),
        rendering_layer_mask: Some(base.rendering_layer_mask),
        material,
        sprite: None,
        sprite_asset,
        color: value.color.map(f64::from),
        flip_x: value.flip_x,
        flip_y: value.flip_y,
    })
}

fn typed_asset(
    src: &mut impl PlanSource,
    path: &Path,
    pptr: PPtr,
    expected: ClassId,
) -> Result<usize, String> {
    let files = src.files();
    if let Ok(file) = files.referenced_file(path, pptr)
        && let Some(found) = class_of(files, &(file, pptr.path_id))
        && found != expected
    {
        return Err(format!(
            "references {found} object {} of file {}; expected {expected}",
            pptr.path_id, pptr.file_id
        ));
    }
    src.asset(path, pptr)
}
