//! The steps of a frame, in call order, before the constants buffer exists: camera passes with
//! their draws, blits and copies.

use std::sync::Arc;

use std::ops::Range;

use rustc_hash::FxHashMap;
use worldrunner_render_post::StageId;
use worldrunner_render_post::contracts::{
    AllocationKey, BufferUse, BufferUseKind, BufferView, RasterId, RasterPass, ResourceUse,
    TypedOperation,
};

use crate::ids::{MaterialId, MeshId, ShaderId, TextureId};
use crate::layers::{Layers, PropertyLayer};
use crate::packet::TargetSignature;
use crate::unity::shader::{PassSelector, ResolveError};

use super::UnmatchedPasses;
use super::blit_steps::{BlitStep, blit_step, copy_step};
use super::build_metrics::ListPlanSpan;
use super::camera_steps;
use super::dots::DotsDraw;
use super::error::{OffscreenError, Refusal};
use super::frame::{CameraUiDraw, GlobalState, Material, OffscreenFrame, Record, Renderer};
use super::frame_draws::{CameraDrawIndex, DrawIndex};
use super::list_replay::{self, Replayed};
use super::list_steps::{self, Written};
use super::mips;
use super::plan::{DrawSpec, Services};
use super::raster::PassRaster;
use super::readback::TapRead;
use super::resample::ResampleStep;
use super::tap;
use super::tracker::Tracker;
use super::vertices::PlannedGeometry;

pub(super) struct PlannedSteps {
    pub(super) steps: Vec<Step>,
    pub(super) taps: Vec<TapRead>,
    pub(super) selected_range: Option<Range<usize>>,
}

/// One draw of a camera's pass.
pub(super) struct CameraDraw {
    pub(super) shader: ShaderId,
    /// The mesh the draw reads, or `None` for a procedural draw, whose shader makes its vertices.
    pub(super) mesh: Option<MeshId>,
    pub(super) topology: wgpu::PrimitiveTopology,
    pub(super) plan: DrawIndex,
    pub(super) geometry: Arc<PlannedGeometry>,
    pub(super) instances: Range<u32>,
    /// The draw args the instance count comes from, when a buffer holds them.
    pub(super) indirect: Option<BufferView>,
    pub(super) signature: TargetSignature,
    pub(super) front_face: wgpu::FrontFace,
    /// The scissor and depth bias the record that made the draw set.
    pub(super) raster: PassRaster,
}

pub(super) enum Step {
    Ready(TypedOperation),
    Camera {
        id: RasterId,
        pass: RasterPass,
        draws: Range<usize>,
    },
    Blit(BlitStep),
    Resample(Box<ResampleStep>),
    DepthCopy(Box<super::depth_copy::DepthCopy>),
    /// A draw list the build before finished and this build proved the same.
    Replay(Box<Replayed>),
}

impl Step {
    /// The draws the step holds planned until it is finished.
    pub(super) fn planned_draws(&self) -> usize {
        match self {
            Self::Camera { draws, .. } => draws.len(),
            Self::Replay(replayed) => replayed.draws,
            Self::Blit(_) => 1,
            Self::Resample(_) | Self::DepthCopy(_) | Self::Ready(_) => 0,
        }
    }
}

/// The global values and keywords the draws read: the frame's own until a record replaces them.
#[derive(Clone, Copy)]
pub(super) struct Globals<'a> {
    pub(super) layer: &'a PropertyLayer,
    pub(super) keywords: &'a [String],
    /// The state the layer and keywords are of, which a retained list compares to find them again.
    pub(super) source: &'a GlobalState,
}

/// How the draws of one pass look: which pass of a shader draws, the view's values, the winding,
/// the globals and the target's formats.
#[derive(Clone, Copy)]
pub(super) struct Look<'a> {
    pub(super) camera_ui: Option<CameraUiDraw>,
    pub(super) selector: &'a PassSelector,
    pub(super) values: &'a PropertyLayer,
    /// The values of the one draw, above its renderer's own: a list item's.
    pub(super) own: Option<&'a PropertyLayer>,
    pub(super) front_face: wgpu::FrontFace,
    pub(super) globals: Globals<'a>,
    pub(super) signature: TargetSignature,
    /// What the pass writes, which its draws may not sample.
    pub(super) written: &'a Written,
    /// The instances of a raw buffer the draw makes, when it makes them.
    pub(super) dots: Option<DotsDraw<'a>>,
}

pub(super) fn raster_id(name: &'static str, index: usize) -> RasterId {
    RasterId::new(
        StageId::new(name, 0),
        u32::try_from(index).unwrap_or(u32::MAX),
    )
}

/// Plans each record of the frame into a step, with the reads the frame's taps ask for placed
/// after the records they name.
///
/// # Errors
/// Fails with the first record the state refuses, which the refusal names.
pub(super) fn plan_steps(
    svc: &mut Services<'_>,
    frame: &OffscreenFrame,
    selected_record: Option<usize>,
    position: (usize, Option<&[usize]>, Option<usize>),
) -> Result<PlannedSteps, Refusal> {
    let mut steps = Vec::with_capacity(frame.records.len());
    let mut taps = Vec::new();
    let mut globals = Globals {
        layer: &frame.globals.values,
        keywords: &frame.globals.keywords,
        source: &frame.globals,
    };
    let selected_range = if let Some(index) = selected_record.filter(|&i| i < frame.records.len()) {
        let record = &frame.records[index];
        plan_range(
            svc,
            frame,
            0..index,
            position,
            &mut globals,
            &mut steps,
            &mut taps,
        )?;
        let before = steps.len();
        plan_one(
            svc,
            frame,
            index,
            position,
            record,
            &mut globals,
            &mut steps,
        )?;
        let selected = before..steps.len();
        taps.extend(tap::plan_taps(svc, frame, index, &mut steps));
        plan_range(
            svc,
            frame,
            index + 1..frame.records.len(),
            position,
            &mut globals,
            &mut steps,
            &mut taps,
        )?;
        Some(selected)
    } else {
        plan_range(
            svc,
            frame,
            0..frame.records.len(),
            position,
            &mut globals,
            &mut steps,
            &mut taps,
        )?;
        None
    };
    taps.extend(tap::past_the_end(frame));
    Ok(PlannedSteps {
        steps,
        taps,
        selected_range,
    })
}

fn plan_range<'a>(
    svc: &mut Services<'_>,
    frame: &'a OffscreenFrame,
    range: Range<usize>,
    position: (usize, Option<&[usize]>, Option<usize>),
    globals: &mut Globals<'a>,
    steps: &mut Vec<Step>,
    taps: &mut Vec<TapRead>,
) -> Result<(), Refusal> {
    for index in range {
        let record = &frame.records[index];
        plan_one(svc, frame, index, position, record, globals, steps)?;
        taps.extend(tap::plan_taps(svc, frame, index, steps));
    }
    Ok(())
}

fn plan_one<'a>(
    svc: &mut Services<'_>,
    frame: &'a OffscreenFrame,
    index: usize,
    position: (usize, Option<&[usize]>, Option<usize>),
    record: &'a Record,
    globals: &mut Globals<'a>,
    steps: &mut Vec<Step>,
) -> Result<(), Refusal> {
    let list_plan = match (record, svc.metrics) {
        (Record::Draws(list), Some(metrics)) => metrics
            .list_plan_classifier
            .and_then(|classify| classify(list))
            .map(|kind| ListPlanSpan::start(metrics, kind)),
        _ => None,
    };
    if let Some(step) = list_replay::replay(svc, frame, (index, record), *globals) {
        steps.push(step);
        return Ok(());
    }
    let (record_offset, record_slots, original_len) = position;
    let slot = record_slots.map_or(index, |slots| slots[index]);
    let split_original_len = original_len.unwrap_or(frame.records.len());
    if frame.is_split_prefix(
        index,
        record_offset,
        record,
        split_original_len,
        record_slots,
    ) {
        plan_record(svc, frame, (index, record), globals, steps)
            .map_err(|error| Refusal::at(index, error))?;
        return Ok(());
    }
    if frame.has_mismatched_split_prefix_len(
        index,
        record_offset,
        record,
        split_original_len,
        record_slots,
    ) && frame.records.len() > 1
    {
        let first_draw_slot = record_slots.map_or(1, |slots| slots[1]);
        let key = super::selection::RecordKey::read(svc.textures, frame, record);
        svc.planning()
            .begin_record(record_offset + first_draw_slot, key);
        svc.planning().finish_record();
    }
    if matches!(
        record,
        Record::CopyTexture { .. } | Record::CopyTextureRegion { .. } | Record::GenerateMips { .. }
    ) {
        plan_record(svc, frame, (index, record), globals, steps)
            .map_err(|error| Refusal::at(index, error))?;
        let key = super::selection::RecordKey::read(svc.textures, frame, record);
        svc.planning().begin_record(record_offset + slot, key);
        svc.planning().finish_record();
        return Ok(());
    }
    let key = super::selection::RecordKey::read(svc.textures, frame, record);
    svc.planning().begin_record(record_offset + slot, key);
    let result = plan_record(svc, frame, (index, record), globals, steps);
    svc.planning().finish_record();
    if let Some(list_plan) = list_plan {
        list_plan.finish_on_miss();
    }
    result.map_err(|error| Refusal::at(index, error))
}

/// Plans one record into the steps it adds to `steps`: none for a record of globals or one that
/// does nothing, which replaces `globals` for the records after it.
fn plan_record<'a>(
    svc: &mut Services<'_>,
    frame: &'a OffscreenFrame,
    (index, record): (usize, &'a Record),
    globals: &mut Globals<'a>,
    steps: &mut Vec<Step>,
) -> Result<(), OffscreenError> {
    let in_force = *globals;
    let step = match record {
        Record::Globals(state) => {
            *globals = Globals {
                layer: &state.values,
                keywords: &state.keywords,
                source: state,
            };
            return Ok(());
        }
        Record::CameraRender { camera, target } => {
            camera_steps::camera_step(svc, frame, index, in_force, (*camera, *target))?
        }
        Record::Blit {
            source,
            target,
            material,
            pass,
        } => blit_step(
            svc,
            frame,
            index,
            in_force,
            (*source, *target),
            (*material, *pass),
        )?,
        Record::CopyTexture { .. } | Record::CopyTextureRegion { .. } => {
            copy_step(svc, index, record)?
        }
        Record::GenerateMips { texture } => {
            steps.extend(mips::generate_steps(svc, steps.len(), *texture)?);
            return Ok(());
        }
        Record::Clear { target, clear } => {
            match list_steps::clear_step(svc, index, target.clone(), clear)? {
                Some(step) => step,
                None => return Ok(()),
            }
        }
        Record::Draws(_) => {
            list_replay::build(svc, frame, (index, record), (in_force, steps.len()))?
        }
        Record::Procedural(draw) => {
            super::procedural::procedural_step(svc, frame, index, in_force, draw)?
        }
    };
    steps.push(step);
    Ok(())
}

/// The layers of a camera draw's values, highest first: the names of the places in an
/// [`Origin::Layer`](super::Origin).
pub const DRAW_LAYERS: [&str; 8] = [
    "per-draw",
    "camera",
    "property block",
    "material",
    "material fallback",
    "globals",
    "declared default below globals",
    "size of the bound texture",
];

/// The depth a camera that clears depth clears to.
pub(super) const DEPTH_CLEAR: f32 = 1.0;

/// Plans one sub-mesh the camera sees as (material, renderer, slot). A sub-mesh with no
/// indices, a draw whose shader has no pass the camera selects, a draw whose pass samples a
/// texture no layer names and a draw whose mesh lacks a channel the pass reads give none; the
/// last three are counted.
pub(super) fn planned_draw(
    svc: &mut Services<'_>,
    frame: &OffscreenFrame,
    look: &Look<'_>,
    (material_id, renderer_id, slot): (MaterialId, crate::ids::RendererId, usize),
) -> Result<Option<CameraDrawIndex>, OffscreenError> {
    let renderer = &frame.renderers[&renderer_id];
    let material = &frame.materials[&material_id];
    let shader = material
        .shader
        .ok_or(OffscreenError::NoShader(material_id))?;
    let layers = DrawLayers::new(
        renderer,
        material,
        slot,
        (look.own, look.values),
        look.globals.layer,
    );
    let spec = DrawSpec {
        shader,
        source: super::selection::DrawSource::Renderer(
            material_id,
            renderer_id,
            slot,
            renderer.mesh,
        ),
        keywords: svc.keywords((material_id, material), look.globals, look.dots.is_some()),
        selector: look.selector,
        layers: layers.all(),
        global_scope: super::packed_blocks::GlobalScope {
            globals: &look.globals.layer.values,
            view: Some(&look.values.values),
        },
        dots: look.dots,
    };
    let Some(sub) = svc.meshes.get(renderer.mesh)?.sub_meshes.get(slot).copied() else {
        return Ok(None);
    };
    if sub.count == 0 {
        return Ok(None);
    }
    require_ui_image(look.camera_ui, material_id, &renderer.block)?;
    // A draw left out after its constants were packed leaves none of them in the frame.
    let mark = svc.draw_mark();
    let planned = camera_draw(svc, &spec, renderer.mesh, (look.signature, look.front_face))
        .and_then(|draw| list_steps::refuse_feedback(svc.draws, draw, look.written));
    if planned.is_err() {
        svc.rollback_draw(mark);
    }
    require_ui_bindings(look.camera_ui, material_id, &planned)?;
    counted(svc, &spec, planned)
}

pub(super) const MAX_DRAW_LAYERS: usize = 9;

/// The renderer draw stack, with the global layer's position explicit for read projection.
pub(super) struct DrawLayers<'a> {
    layers: [&'a PropertyLayer; MAX_DRAW_LAYERS],
    globals: usize,
}

impl<'a> DrawLayers<'a> {
    pub(super) fn new(
        renderer: &'a Renderer,
        material: &'a Material,
        slot: usize,
        (own, view): (Option<&'a PropertyLayer>, &'a PropertyLayer),
        globals: &'a PropertyLayer,
    ) -> Self {
        let mut layers = [globals; MAX_DRAW_LAYERS];
        let mut index = 0;
        for layer in [
            own,
            Some(&renderer.per_draw),
            Some(view),
            renderer.slot_blocks.get(&slot),
            Some(&renderer.block),
            Some(&material.properties),
            Some(&material.fallback),
        ]
        .into_iter()
        .flatten()
        {
            layers[index] = layer;
            index += 1;
        }
        layers[index + 1] = &material.below_globals;
        Self {
            layers,
            globals: index,
        }
    }

    pub(super) fn all(&self) -> Layers<'_> {
        Layers::new(&self.layers[..self.globals + 2])
    }

    pub(super) fn above_globals(&self) -> Layers<'_> {
        Layers::new(&self.layers[..self.globals])
    }
}

fn require_ui_image(
    ui: Option<CameraUiDraw>,
    material: MaterialId,
    block: &PropertyLayer,
) -> Result<(), OffscreenError> {
    if let Some(ui) = ui
        && let Some(image) = ui.image
        && !block.textures.contains_key("_MainTex")
    {
        return Err(ui_binding_refusal(
            ui,
            material,
            &format!("UI image {image} has no GPU binding for _MainTex"),
        ));
    }
    Ok(())
}

fn require_ui_bindings(
    ui: Option<CameraUiDraw>,
    material: MaterialId,
    planned: &Result<CameraDrawIndex, OffscreenError>,
) -> Result<(), OffscreenError> {
    if let Some(ui) = ui
        && let Err(
            error @ (OffscreenError::MissingTexture { .. }
            | OffscreenError::UnknownTexture(_)
            | OffscreenError::MissingBuffer { .. }),
        ) = planned
    {
        return Err(ui_binding_refusal(ui, material, &error.to_string()));
    }
    Ok(())
}

fn ui_binding_refusal(ui: CameraUiDraw, material: MaterialId, reason: &str) -> OffscreenError {
    let (world, slot, generation) = ui.camera;
    OffscreenError::Refused(format!(
        "missing UI binding for camera {world}:{slot}:{generation}, canvas layer {}, material {material:?}: {reason}",
        ui.canvas_layer
    ))
}

/// The draw `planned` made, or `None` when it was left out for a cause the report counts: no
/// pass the selector picks, a texture or structured buffer no layer names, a mesh channel the
/// pass reads or a texture the pass samples and draws into. Other errors fail the frame.
pub(super) fn counted(
    svc: &mut Services<'_>,
    spec: &DrawSpec<'_>,
    planned: Result<CameraDrawIndex, OffscreenError>,
) -> Result<Option<CameraDrawIndex>, OffscreenError> {
    match planned {
        Ok(draw) => {
            let row = &svc.draws.camera[draw.0];
            svc.counts.note_defaulted(&row.geometry.vertices.defaulted);
            svc.note_kept(row.plan);
            Ok(Some(draw))
        }
        Err(OffscreenError::Resolve(ResolveError::NoPass { .. })) => {
            svc.counts.unmatched += 1;
            left_out(svc, spec.shader, spec.selector);
            Ok(None)
        }
        Err(OffscreenError::MissingTexture { name }) => {
            svc.counts.missing_texture += 1;
            *svc.counts.current.textures.entry(name.clone()).or_default() += 1;
            *svc.counts.missing_textures.entry(name).or_default() += 1;
            Ok(None)
        }
        Err(OffscreenError::MissingBuffer { name }) => {
            *svc.counts.missing_buffers.entry(name).or_default() += 1;
            Ok(None)
        }
        Err(OffscreenError::MissingChannel { channel, input, .. }) => {
            svc.counts.missing_channel += 1;
            *svc.counts
                .current
                .channels
                .entry((channel, input))
                .or_default() += 1;
            *svc.counts
                .missing_channels
                .entry((channel, input))
                .or_default() += 1;
            Ok(None)
        }
        Err(OffscreenError::FeedbackLoop(texture)) => {
            svc.counts.feedback_loop += 1;
            *svc.counts.feedback_loops.entry(texture).or_default() += 1;
            Ok(None)
        }
        Err(error) => Err(error),
    }
}

/// Counts a draw left out because `shader` has no pass `selector` selects.
fn left_out(svc: &mut Services<'_>, shader: ShaderId, selector: &PassSelector) {
    let (key, selected) = match selector {
        PassSelector::Tag { key, values } | PassSelector::TagWithUntagged { key, values, .. } => {
            (key.clone(), values.clone())
        }
        PassSelector::Index(index) => ("index".to_owned(), vec![index.to_string()]),
    };
    let (passes, tags) = svc
        .shaders
        .get(&shader)
        .map_or((0, Vec::new()), |shader| shader.pass_tags(&key));
    let found = svc.counts.unmatched_passes.iter_mut().find(|entry| {
        entry.key == key
            && entry.selected == selected
            && entry.tags == tags
            && entry.passes == passes
    });
    if let Some(entry) = found {
        entry.draws += 1;
    } else {
        svc.counts.unmatched_passes.push(UnmatchedPasses {
            key,
            selected,
            tags,
            passes,
            draws: 1,
        });
    }
}

pub(super) fn camera_draw(
    svc: &mut Services<'_>,
    spec: &DrawSpec<'_>,
    mesh: MeshId,
    (signature, front_face): (TargetSignature, wgpu::FrontFace),
) -> Result<CameraDrawIndex, OffscreenError> {
    let (plan, geometry) = svc.plan_program(spec)?;
    Ok(svc.draws.push_camera(CameraDraw {
        shader: spec.shader,
        mesh: Some(mesh),
        topology: wgpu::PrimitiveTopology::TriangleList,
        plan,
        instances: geometry.draw.instances.clone(),
        indirect: None,
        geometry,
        signature,
        front_face,
        raster: PassRaster::default(),
    }))
}

pub(super) fn require_render_texture(
    svc: &Services<'_>,
    id: TextureId,
) -> Result<(), OffscreenError> {
    if svc.textures.get(id)?.spec.is_none() {
        return Err(OffscreenError::NotRenderTexture(id));
    }
    Ok(())
}

pub(super) fn push_use(uses: &mut Vec<ResourceUse>, usage: ResourceUse) {
    let same = |other: &ResourceUse| {
        other.view.allocation() == usage.view.allocation()
            && other.view.range() == usage.view.range()
            && other.view.version() == usage.view.version()
    };
    if !uses.iter().any(same) {
        uses.push(usage);
    }
}

pub(super) fn push_buffer_use(uses: &mut Vec<BufferUse>, usage: BufferUse) {
    let same = |other: &BufferUse| {
        other.view.allocation() == usage.view.allocation()
            && other.view.range() == usage.view.range()
            && other.view.version() == usage.view.version()
            && other.kind == usage.kind
    };
    if !uses.iter().any(same) {
        uses.push(usage);
    }
}

/// The buffer reads of one operation, with the reads of one buffer at one version in one kind
/// merged into a single use over the span they cover.
///
/// The contract checks every use against every other and every binding against the uses, so an
/// operation of many draws that declared each draw's slice of a shared buffer would cost the
/// square of its draws. A read is a declaration that the pass may read the span, and reads do not
/// conflict, so the span stands for each of the reads in it.
#[derive(Default)]
pub(super) struct BufferReads {
    places: FxHashMap<(AllocationKey, u32, u8), usize>,
    spans: Vec<(BufferUse, Range<u64>)>,
}

impl BufferReads {
    pub(super) fn add(&mut self, usage: &BufferUse) {
        let view = &usage.view;
        let key = (view.allocation(), view.version(), kind_rank(usage.kind));
        let range = view.range();
        if let Some(&place) = self.places.get(&key) {
            let span = &mut self.spans[place].1;
            span.start = span.start.min(range.start);
            span.end = span.end.max(range.end);
        } else {
            self.places.insert(key, self.spans.len());
            self.spans.push((usage.clone(), range));
        }
    }

    /// The merged uses, in the order their buffers were first read. The reads start empty again
    /// and keep their capacity for the next pass.
    pub(super) fn finish(&mut self, tracker: &Tracker) -> Result<Vec<BufferUse>, OffscreenError> {
        self.places.clear();
        let mut merged = Vec::with_capacity(self.spans.len());
        for (usage, span) in self.spans.drain(..) {
            let view = tracker.buffer_view(usage.view.allocation(), span, usage.view.version())?;
            merged.push(BufferUse { view, ..usage });
        }
        Ok(merged)
    }
}

fn kind_rank(kind: BufferUseKind) -> u8 {
    match kind {
        BufferUseKind::Uniform => 0,
        BufferUseKind::Storage => 1,
        BufferUseKind::Vertex => 2,
        BufferUseKind::Index => 3,
        BufferUseKind::Copy => 4,
        BufferUseKind::Indirect => 5,
    }
}
