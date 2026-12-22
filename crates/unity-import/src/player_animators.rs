//! `Animator` components of a player and the controller assets they reference, as plan
//! components and assets.
//!
//! An animator plans with its settings and the asset index of its controller, which is an
//! `AnimatorController` or an `AnimatorOverrideController`. A controller plans with the clips
//! and parameters it lists, and an override controller with its base controller and clip replacements;
//! an imported clip supplies its name only. Each distinct
//! controller and clip plans once, whoever references it. An avatar is not an asset of the plan:
//! a skinned renderer with no bones takes its skeleton from the avatar of its animator while the
//! prefab or scene is planned (see `player_plan`). A controller or clip reference the plan cannot
//! hold binds null and is listed. Scene plans hold the same controller assets as resource plans,
//! with each dependency planned before the asset that names it.

use serde::Serialize;
use worldrunner_unity_serialized::{
    ClassId,
    animator::{AnimationClip, Animator, AnimatorOverrideController},
    animator_controller::{AnimatorController, ControllerParameter, ParameterDefault},
    object::PPtr,
};

use crate::{
    PlayerError,
    plan::{PlanAsset, PlanComponent},
    player_files::PlayerFiles,
    player_resources::{ObjectKey, Registry, ResourceAsset},
    player_shader_refs::class_of,
};

/// A clip of an override controller's base and the clip that replaces it; a null replacement
/// leaves the original in place.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub struct PlanClipOverride {
    pub original: Option<usize>,
    pub replacement: Option<usize>,
}

/// A planned controller parameter with its typed default.
#[derive(Clone, Debug, Serialize)]
pub struct PlanAnimatorParameter {
    pub name: String,
    pub name_hash: i32,
    #[serde(flatten)]
    pub default: PlanParameterDefault,
}

#[derive(Clone, Copy, Debug, Serialize)]
#[serde(tag = "type", content = "default")]
pub enum PlanParameterDefault {
    Float(f32),
    Int(i32),
    Bool(bool),
    Trigger(bool),
}

impl From<ControllerParameter> for PlanAnimatorParameter {
    fn from(parameter: ControllerParameter) -> Self {
        let default = match parameter.default {
            ParameterDefault::Float(value) => PlanParameterDefault::Float(value),
            ParameterDefault::Int(value) => PlanParameterDefault::Int(value),
            ParameterDefault::Bool(value) => PlanParameterDefault::Bool(value),
            ParameterDefault::Trigger(value) => PlanParameterDefault::Trigger(value),
        };
        Self {
            name: parameter.name,
            name_hash: parameter.name_hash,
            default,
        }
    }
}

/// The plan animator for a decoded one. `resolve` gives the asset index of its controller; a
/// reference it cannot resolve is `None` and listed in `differences`.
pub(crate) fn plan_animator(
    owner: &str,
    animator: &Animator,
    resolve: impl FnOnce(PPtr) -> Result<usize, String>,
    differences: &mut Vec<String>,
) -> PlanComponent {
    let controller = if animator.controller.is_null() {
        None
    } else {
        resolve(animator.controller)
            .map_err(|cause| differences.push(format!("{owner}: Animator controller {cause}")))
            .ok()
    };
    PlanComponent::Animator {
        enabled: animator.enabled,
        controller,
        culling_mode: animator.culling_mode,
        update_mode: animator.update_mode,
        apply_root_motion: animator.motion.apply_root_motion,
        linear_velocity_blending: animator.motion.linear_velocity_blending,
        stabilize_feet: animator.motion.stabilize_feet,
        keep_state_on_disable: animator.on_disable.keep_state,
        write_defaults_on_disable: animator.on_disable.write_defaults,
    }
}

/// The decoded controller of the animation object `key`, for the plan that holds it.
pub(crate) enum Decoded {
    Clip(AnimationClip),
    Controller(AnimatorController),
    Override(AnimatorOverrideController),
}

pub(crate) fn decode_animation(
    files: &mut PlayerFiles,
    key: &ObjectKey,
    class: ClassId,
) -> Result<Decoded, PlayerError> {
    let (file, path_id) = key;
    if class == ClassId::ANIMATION_CLIP {
        return Ok(Decoded::Clip(files.open_path(file)?.decode(*path_id)?));
    }
    if class == ClassId::ANIMATOR_CONTROLLER {
        return Ok(Decoded::Controller(
            files.open_path(file)?.decode(*path_id)?,
        ));
    }
    Ok(Decoded::Override(files.open_path(file)?.decode(*path_id)?))
}

/// The classes a clip reference may name, and those a base controller reference may name. The
/// first of each is the one a refusal names.
const CLIP: &[ClassId] = &[ClassId::ANIMATION_CLIP];
const CONTROLLER: &[ClassId] = &[
    ClassId::ANIMATOR_CONTROLLER,
    ClassId::ANIMATOR_OVERRIDE_CONTROLLER,
];

/// Gives the asset index of a reference from an object in a file, or why the plan cannot hold
/// it. The last argument lists the classes the reference may name.
type Resolve<'a> =
    dyn FnMut(&std::path::Path, PPtr, &'static [ClassId]) -> Result<usize, String> + 'a;

/// Refuses a reference to an object of a class other than those in `expected`, so that a loader
/// never receives the index of the wrong kind of asset. A reference to an object that no file
/// holds passes, and resolving it reports why.
pub(crate) fn check_class(
    files: &mut PlayerFiles,
    owner: &std::path::Path,
    pptr: PPtr,
    expected: &[ClassId],
) -> Result<(), String> {
    let Ok(file) = files.referenced_file(owner, pptr) else {
        return Ok(());
    };
    match class_of(files, &(file, pptr.path_id)) {
        Some(found) if !expected.contains(&found) => Err(format!(
            "references {found} object {} of file {}, which is not an {}",
            pptr.path_id, pptr.file_id, expected[0]
        )),
        _ => Ok(()),
    }
}

/// A reference from the animation object `key` to one of the `expected` classes, resolved by
/// `resolve` and noted in `notes` with `place` when it cannot be held; `None` for a null
/// reference.
fn resolve_reference(
    resolve: &mut Resolve<'_>,
    key: &ObjectKey,
    pptr: PPtr,
    expected: &'static [ClassId],
    place: &str,
    notes: &mut Vec<String>,
) -> Option<usize> {
    if pptr.is_null() {
        return None;
    }
    resolve(&key.0, pptr, expected)
        .map_err(|cause| notes.push(format!("{place} {cause}")))
        .ok()
}

fn plan_clip_override(
    resolve: &mut Resolve<'_>,
    key: &ObjectKey,
    pair: (PPtr, PPtr),
    place: &str,
    notes: &mut Vec<String>,
) -> PlanClipOverride {
    let (original, replacement) = pair;
    PlanClipOverride {
        original: resolve_reference(
            resolve,
            key,
            original,
            CLIP,
            &format!("{place} original clip"),
            notes,
        ),
        replacement: resolve_reference(
            resolve,
            key,
            replacement,
            CLIP,
            &format!("{place} replacement clip"),
            notes,
        ),
    }
}

/// The planned controller asset for the decoded animation object `key`, resolving each
/// reference with `resolve` and noting the ones it cannot hold in `notes`. Dependencies are
/// resolved before the asset that names them, so a caller that plans as it resolves keeps
/// them before it. `resolve` is given the classes a reference may name and refuses others.
pub(crate) fn plan_decoded(
    key: &ObjectKey,
    decoded: Decoded,
    resolve: &mut Resolve<'_>,
    notes: &mut Vec<String>,
) -> PlanAsset {
    match decoded {
        Decoded::Clip(clip) => PlanAsset::AnimationClip { name: clip.name },
        Decoded::Controller(controller) => {
            let place = format!("animator controller {}: clip", controller.name);
            let clips = controller
                .clips
                .iter()
                .map(|&clip| resolve_reference(resolve, key, clip, CLIP, &place, notes))
                .collect();
            PlanAsset::AnimatorController {
                name: controller.name,
                clips,
                parameters: controller.parameters.into_iter().map(Into::into).collect(),
            }
        }
        Decoded::Override(controller) => {
            let place = format!("animator override controller {}:", controller.name);
            let base_controller = resolve_reference(
                resolve,
                key,
                controller.base_controller,
                CONTROLLER,
                &format!("{place} base controller"),
                notes,
            );
            let overrides = controller
                .overrides
                .iter()
                .map(|pair| {
                    plan_clip_override(
                        resolve,
                        key,
                        (pair.original, pair.replacement),
                        &place,
                        notes,
                    )
                })
                .collect();
            PlanAsset::AnimatorOverrideController {
                name: controller.name,
                base_controller,
                overrides,
            }
        }
    }
}

/// The plan asset for the animation object `key` of `class`, which is a clip, a controller or
/// an override controller, as a resource plan holds it.
///
/// # Errors
/// Fails when the object does not decode.
pub(crate) fn plan_animation_asset(
    registry: &mut Registry,
    key: &ObjectKey,
    class: ClassId,
) -> Result<ResourceAsset, PlayerError> {
    let decoded = decode_animation(&mut registry.files, key, class)?;
    let mut notes = Vec::new();
    let asset = plan_decoded(
        key,
        decoded,
        &mut |owner, pptr, expected| {
            check_class(&mut registry.files, owner, pptr, expected)?;
            registry.asset_index(owner, pptr)
        },
        &mut notes,
    );
    registry.notes.append(&mut notes);
    Ok(match asset {
        PlanAsset::AnimationClip { name } => ResourceAsset::AnimationClip { name },
        PlanAsset::AnimatorController {
            name,
            clips,
            parameters,
        } => ResourceAsset::AnimatorController {
            name,
            clips,
            parameters,
        },
        PlanAsset::AnimatorOverrideController {
            name,
            base_controller,
            overrides,
        } => ResourceAsset::AnimatorOverrideController {
            name,
            base_controller,
            overrides,
        },
        _ => unreachable!("animation planning builds only animation assets"),
    })
}
