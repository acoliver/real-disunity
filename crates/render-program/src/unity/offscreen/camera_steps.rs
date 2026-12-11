//! The step of a camera render record: the sub-meshes its camera sees, planned from the frame or
//! replayed from the recipe an earlier build kept, and the raster pass over their draws.

use std::collections::BTreeSet;
use std::ops::Range;

use worldrunner_render_post::contracts::{RasterId, RasterPass};

use crate::ids::{CameraId, TextureId};

use super::counts::DrawCounts;
use super::error::OffscreenError;
use super::frame::{Attachment, Attachments, Camera, OffscreenFrame, Record};
use super::list_steps::{self, Loads, Written};
use super::pass_report::{pass_report, program_probes};
use super::plan::Services;
use super::retained_recipes::{CameraRecipe, Inputs, VisibleDraw};
use super::steps::{
    DEPTH_CLEAR, Globals, Look, Step, planned_draw, raster_id, require_render_texture,
};
use super::{CameraCauses, CameraDraws, StateVariant};

/// What the services held before a camera's draws were planned, which the camera's report is
/// measured against.
struct Scope {
    counted_before: Option<DrawCounts>,
    unmatched: usize,
    missing_texture: usize,
    missing_channel: usize,
    feedback_loop: usize,
    outer_missing: BTreeSet<String>,
    variant: Option<StateVariant>,
}

impl Scope {
    /// Opens the scope of a camera that draws into `target`, so its draws are counted apart.
    fn open(svc: &mut Services<'_>, frame: &OffscreenFrame, target: TextureId) -> Self {
        let counted_before = frame
            .probe
            .test_targets
            .contains(&target)
            .then(|| svc.counts.clone());
        let scope = Self {
            counted_before,
            unmatched: svc.counts.unmatched,
            missing_texture: svc.counts.missing_texture,
            missing_channel: svc.counts.missing_channel,
            feedback_loop: svc.counts.feedback_loop,
            outer_missing: std::mem::take(svc.missing),
            variant: frame.probe.variants.get(&target).copied(),
        };
        svc.counts.current = CameraCauses::default();
        svc.probing = frame.probe.targets.contains(&target);
        svc.constant_fragment = scope
            .variant
            .is_some_and(|variant| variant.constant_fragment);
        scope
    }

    /// Closes the scope after the camera's `draws` were planned and reports them.
    fn close(
        self,
        svc: &mut Services<'_>,
        frame: &OffscreenFrame,
        (camera_id, camera, target): (CameraId, &Camera, TextureId),
        draws: &Range<usize>,
    ) {
        svc.constant_fragment = false;
        let probed = std::mem::take(&mut svc.probing);
        svc.counts.cameras.push(CameraDraws {
            camera: camera_id,
            target,
            drawn: draws.len(),
            unmatched: svc.counts.unmatched - self.unmatched,
            missing_texture: svc.counts.missing_texture - self.missing_texture,
            missing_channel: svc.counts.missing_channel - self.missing_channel,
            feedback_loop: svc.counts.feedback_loop - self.feedback_loop,
        });
        let causes = std::mem::take(&mut svc.counts.current);
        svc.counts.camera_causes.push(causes);
        let without_value = std::mem::replace(svc.missing, self.outer_missing);
        let mut report = pass_report(
            (camera_id, target),
            (&*svc, camera),
            &svc.draws.camera[draws.clone()],
            &without_value,
        );
        if probed {
            report.programs = program_probes(svc, &frame.probe, &svc.draws.camera[draws.clone()]);
        }
        svc.counts.passes.push(report);
        svc.missing.extend(without_value);
        if let Some(before) = self.counted_before {
            svc.counts.forget_since(before);
        }
    }
}

/// Plans each of `visible`, trusting the selection a recipe kept for a draw, and returns what the
/// plan of each draw used.
fn plan_visible(
    svc: &mut Services<'_>,
    frame: &OffscreenFrame,
    look: &Look<'_>,
    visible: &[VisibleDraw],
    variant: Option<StateVariant>,
) -> Result<Vec<VisibleDraw>, OffscreenError> {
    let mut used = Vec::with_capacity(visible.len());
    for kept in visible {
        svc.replay.trusted = kept.selection;
        svc.replay.used = None;
        let planned = planned_draw(svc, frame, look, kept.draw)?;
        if let (Some(index), Some(variant)) = (planned, variant) {
            let plan = svc.draws.camera[index.0].plan;
            variant.apply(&mut svc.draws.plan_mut(plan).state);
        }
        used.push(VisibleDraw {
            draw: kept.draw,
            selection: svc.replay.used.take(),
        });
    }
    Ok(used)
}

pub(super) fn camera_step(
    svc: &mut Services<'_>,
    frame: &OffscreenFrame,
    (index, record): (usize, &Record),
    globals: Globals<'_>,
    (camera_id, target): (CameraId, TextureId),
) -> Result<Step, OffscreenError> {
    let camera = frame
        .cameras
        .get(&camera_id)
        .ok_or_else(|| OffscreenError::Unknown(format!("camera {camera_id:?}")))?;
    require_render_texture(svc, target)?;
    let signature = svc.signature(target)?;
    let cells = list_steps::written(svc, &whole_target(target))?;
    let reusable = !probed(frame, target);
    let recipe = svc
        .recipes
        .filter(|_| reusable)
        .and_then(|book| book.matching(index, &inputs(svc, frame, record, (camera, globals))));
    let planned;
    let visible: &[VisibleDraw] = if let Some(recipe) = recipe {
        &recipe.draws
    } else {
        planned = visible_draws(svc, frame, camera)?;
        &planned
    };
    let start = svc.draws.reserve(visible.len());
    let scope = Scope::open(svc, frame, target);
    let look = Look {
        camera_ui: None,
        selector: &camera.pass,
        values: &camera.values,
        own: None,
        front_face: camera.front_face,
        globals,
        signature,
        written: &cells,
        dots: None,
    };
    let variant = scope.variant;
    let used = plan_visible(svc, frame, &look, visible, variant)?;
    let draws = start..svc.draws.camera.len();
    scope.close(svc, frame, (camera_id, camera, target), &draws);
    let pass = camera_pass(
        svc,
        raster_id("offscreen camera", index),
        camera,
        &cells,
        draws.clone(),
    )?;
    if recipe.is_some() {
        svc.fresh.replayed(index, draws.len());
    } else if reusable && svc.fresh.enabled() {
        let kept = CameraRecipe::capture(&inputs(svc, frame, record, (camera, globals)), used);
        svc.fresh.planned(index, kept);
    }
    Ok(Step::Camera {
        id: pass.id,
        pass,
        draws,
    })
}

/// What a camera record's recipe depends on, as the services see it now.
fn inputs<'a>(
    svc: &'a Services<'_>,
    frame: &'a OffscreenFrame,
    record: &'a Record,
    (camera, globals): (&'a Camera, Globals<'a>),
) -> Inputs<'a> {
    Inputs {
        frame,
        record,
        camera,
        globals: globals.source,
        textures: svc.textures,
        meshes: svc.meshes,
        state_names: svc.selection_inputs.state_names(),
    }
}

/// Whether a probe or a test render looks at `target`, which plans its camera records cold.
fn probed(frame: &OffscreenFrame, target: TextureId) -> bool {
    let probe = &frame.probe;
    probe.targets.contains(&target)
        || probe.test_targets.contains(&target)
        || probe.variants.contains_key(&target)
}

/// The material and renderer of every sub-mesh the camera sees, as (material, renderer, slot), in
/// render queue order. Equal queues keep the renderers' order. Nothing is sorted front to back.
fn visible_draws(
    svc: &Services<'_>,
    frame: &OffscreenFrame,
    camera: &Camera,
) -> Result<Vec<VisibleDraw>, OffscreenError> {
    let mut draws = Vec::new();
    for (renderer_id, renderer) in &frame.renderers {
        if !camera.draws(*renderer_id, renderer.layer) {
            continue;
        }
        let mesh = svc.meshes.get(renderer.mesh)?;
        for slot in 0..mesh.sub_meshes.len().min(renderer.materials.len()) {
            let material_id = renderer.materials[slot];
            let material = frame
                .materials
                .get(&material_id)
                .ok_or(OffscreenError::UnknownMaterial(material_id))?;
            draws.push((material.render_queue, material_id, *renderer_id, slot));
        }
    }
    draws.sort_by_key(|draw| draw.0);
    Ok(draws
        .into_iter()
        .map(|(_, material, renderer, slot)| VisibleDraw {
            draw: (material, renderer, slot),
            selection: None,
        })
        .collect())
}

/// The raster pass of a camera: clears or loads its target and depth, and reads every texture its
/// draws sample.
fn camera_pass(
    svc: &mut Services<'_>,
    id: RasterId,
    camera: &Camera,
    cells: &Written,
    draws: Range<usize>,
) -> Result<RasterPass, OffscreenError> {
    let loads = Loads {
        color: camera.clear_color,
        depth: camera.clear_depth.then_some(DEPTH_CLEAR),
    };
    list_steps::attachments_pass(svc, id, cells, &loads, draws)
}

/// The color and depth of a render texture at its base level: what a camera renders into.
fn whole_target(texture: TextureId) -> Attachments {
    let whole = Some(Attachment { texture, mip: 0 });
    Attachments::single(whole, whole)
}
