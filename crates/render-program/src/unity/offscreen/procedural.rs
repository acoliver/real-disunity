//! Procedural draws: a material's passes over vertices the vertex stage makes from the vertex and
//! instance index, with no mesh.
//!
//! The draw plans its program, constants, textures and render state as a list item does, with
//! the draw's own values in place of a renderer's and an empty property block. It binds no
//! vertex buffer and no index: the geometry is the vertex range `0..vertices` over the instance
//! range `0..instances`, in the draw's topology. A pass whose vertex stage declares vertex inputs
//! is refused by name, since nothing feeds them; there is no constant stand-in.

use crate::layers::Layers;
use crate::packet::TargetSignature;

use super::error::OffscreenError;
use super::frame::{OffscreenFrame, ProceduralDraw};
use super::frame_draws::CameraDrawIndex;
use super::list_steps::{self, Loads};
use super::plan::{DrawSpec, Services};
use super::raster::{self, PassRaster};
use super::steps::{CameraDraw, Globals, Step, counted, raster_id};

/// The raster step of a procedural draw: one draw for each pass that plans, into the draw's
/// attachments, loading what they hold.
pub(super) fn procedural_step(
    svc: &mut Services<'_>,
    frame: &OffscreenFrame,
    index: usize,
    globals: Globals<'_>,
    draw: &ProceduralDraw,
) -> Result<Step, OffscreenError> {
    let target = list_steps::usable(svc, draw.target.clone())?;
    let signature = list_steps::signature(svc, &target)?;
    let size = list_steps::target_size(svc, &target)?;
    let raster = raster::resolve(&draw.raster, size);
    let material = frame
        .materials
        .get(&draw.material)
        .ok_or(OffscreenError::UnknownMaterial(draw.material))?;
    let shader = material
        .shader
        .ok_or(OffscreenError::NoShader(draw.material))?;
    let layers = [
        &draw.per_draw,
        &draw.values,
        &material.properties,
        &material.fallback,
        globals.layer,
        &material.below_globals,
    ];
    let cells = list_steps::written(svc, &target)?;
    // A scissor with no texel in it leaves nothing to draw.
    let passes = raster.map_or(&[][..], |_| draw.passes.as_slice());
    let start = svc.draws.reserve(passes.len());
    for selector in passes {
        let spec = DrawSpec {
            shader,
            source: super::selection::DrawSource::Generated(
                draw.material,
                draw.topology,
                draw.vertices,
                draw.instances,
            ),
            keywords: svc.keywords((draw.material, material), globals, false),
            selector,
            layers: Layers::new(&layers),
            global_scope: super::packed_blocks::GlobalScope {
                globals: &globals.layer.values,
                view: Some(&draw.values.values),
            },
            dots: None,
        };
        let mark = svc.draw_mark();
        let planned = generated(svc, &spec, draw, signature)
            .and_then(|planned| list_steps::refuse_feedback(svc.draws, planned, &cells));
        if planned.is_err() {
            svc.rollback_draw(mark);
        }
        if let Some(planned) = counted(svc, &spec, planned)? {
            svc.draws.camera[planned.0].raster = raster.unwrap_or_default();
        }
    }
    let draws = start..svc.draws.camera.len();
    let loads = Loads {
        color: None,
        depth: None,
    };
    procedural_pass(svc, index, &cells, draws, &loads)
}

fn procedural_pass(
    svc: &mut Services<'_>,
    index: usize,
    cells: &list_steps::Written,
    draws: std::ops::Range<usize>,
    loads: &Loads,
) -> Result<Step, OffscreenError> {
    let pass = list_steps::attachments_pass(
        svc,
        raster_id("offscreen procedural", index),
        cells,
        loads,
        draws.clone(),
    )?;
    Ok(Step::Camera {
        id: pass.id,
        pass: Box::new(pass),
        draws,
    })
}

/// The draw of one pass over generated vertices.
fn generated(
    svc: &mut Services<'_>,
    spec: &DrawSpec<'_>,
    draw: &ProceduralDraw,
    signature: TargetSignature,
) -> Result<CameraDrawIndex, OffscreenError> {
    let (plan, geometry) = svc.plan_program(spec)?;
    Ok(svc.draws.push_camera(CameraDraw {
        shader: spec.shader,
        mesh: None,
        topology: draw.topology,
        plan,
        instances: geometry.draw.instances.clone(),
        indirect: None,
        geometry,
        signature,
        front_face: draw.front_face,
        raster: PassRaster::default(),
    }))
}
