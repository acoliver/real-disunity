//! Transient world triangles in the forward frame's existing transparent-alpha slot.
mod pipeline;

use super::pass_plan::OpaqueRouting;
use super::snapshot_capture::ComposedCapture;
use super::{ComposedFrameInput, FrameInput, FrameRenderer, PassPlan, PassTarget};
use pipeline::{Pipelines, Signature};
use std::sync::Arc;
use worldrunner_render_gpu::census::{CensusEntry, ResourceClass};
use worldrunner_render_plan::world_procedural::{WorldProceduralFrame, WorldProceduralMaterial};
use worldrunner_render_post::{
    AttachmentLoad, BorrowedFeature, DrawContext, FeatureDeclaration, FeaturePass, FrameError,
    PassDeclaration, PassEntry, PassSlot, PrepareContext, PreparedFeature,
};

const LABEL: &str = "world procedural meshes";
const STRIDE: usize = 20;
const CAMERA_BYTES: u64 = 128;
const PARAMETER_BYTES: u64 = 32;

#[derive(Default)]
pub(super) struct Stage {
    pub(super) frame: Option<Arc<WorldProceduralFrame>>,
    resources: Arc<parking_lot::RwLock<Resources>>,
}

#[derive(Default)]
struct Resources {
    pipelines: Option<Pipelines>,
    slots: [Slot; 3],
}

#[derive(Default)]
struct Slot {
    vertices: Option<wgpu::Buffer>,
    camera: Option<wgpu::Buffer>,
    parameters: Option<wgpu::Buffer>,
    _counted_vertices: Option<CensusEntry>,
    _counted_camera: Option<CensusEntry>,
    _counted_parameters: Option<CensusEntry>,
}

struct Feature {
    entry: PassEntry,
    frame: Arc<WorldProceduralFrame>,
    resources: Arc<parking_lot::RwLock<Resources>>,
    camera: [glam::Mat4; 2],
    slot: usize,
    draw: Option<Draw>,
}

struct Draw {
    vertices: wgpu::Buffer,
    bindings: wgpu::BindGroup,
    hard: wgpu::RenderPipeline,
    soft: wgpu::RenderPipeline,
    line_hard: wgpu::RenderPipeline,
    line_soft: wgpu::RenderPipeline,
}

impl FrameRenderer {
    /// Replaces the world mesh list for subsequent composed frames. Pass `None` to clear it.
    pub fn set_world_procedural_frame(&mut self, frame: Option<Arc<WorldProceduralFrame>>) {
        self.procedural.frame = frame.filter(|frame| !frame.draws().is_empty());
    }

    /// Camera-aware composition for stock and external features, including declaration-requested
    /// snapshots. Forward any [`super::StockSceneFeature::take_offscreen_operations`] result here.
    /// The optional binding in `input` supplies shared shadows.
    ///
    /// # Errors
    /// Returns validation and preparation errors, or a refused program entry. Abandon the frame
    /// on failure.
    pub fn encode_frame(
        &mut self,
        device: &wgpu::Device,
        encoder: &mut wgpu::CommandEncoder,
        plan: PassPlan<'_>,
        program: Option<&worldrunner_render_program::offscreen::AdmittedOffscreen>,
        features: &mut [BorrowedFeature<'_>],
        input: FrameInput<'_>,
    ) -> Result<(), FrameError> {
        self.encode_authored_frame(
            device,
            encoder,
            ComposedCapture {
                plan,
                program,
                features,
                input: &ComposedFrameInput {
                    frame: input,
                    mesh_alpha: None,
                },
            },
        )
    }

    pub(crate) fn encode_authored_frame(
        &mut self,
        device: &wgpu::Device,
        encoder: &mut wgpu::CommandEncoder,
        composed: ComposedCapture<'_, '_, '_, '_, '_>,
    ) -> Result<(), FrameError> {
        let Some(frame) = self.procedural.frame.clone() else {
            return self.encode_composed_frame(device, encoder, composed);
        };
        let ComposedCapture {
            plan,
            program,
            features,
            input,
        } = composed;
        let (pass, declaration) = schedule(&OpaqueRouting::new(plan.passes, input.mesh_alpha))?;
        let mut draw = Feature {
            entry: pass.entry(),
            frame,
            resources: self.procedural.resources.clone(),
            camera: [
                input.frame.uniform.view_projection,
                input.frame.uniform.view * input.frame.uniform.view_projection.inverse(),
            ],
            slot: self.frame_slot,
            draw: None,
        };
        let mut passes = plan.passes.to_vec();
        passes.push(pass);
        let mut combined: Vec<_> = features
            .iter_mut()
            .map(|feature| BorrowedFeature {
                declaration: feature.declaration.clone(),
                prepared: &mut *feature.prepared,
            })
            .collect();
        combined.push(BorrowedFeature {
            declaration,
            prepared: &mut draw,
        });
        let plan = PassPlan {
            passes: &passes,
            views: plan.views,
        };
        self.encode_composed_frame(
            device,
            encoder,
            ComposedCapture {
                plan,
                program,
                features: &mut combined,
                input,
            },
        )
    }
}

fn schedule(
    routing: &OpaqueRouting<'_>,
) -> Result<(PassDeclaration, FeatureDeclaration), FrameError> {
    let opaque = routing.select()?.pass;
    let passes = routing.passes;
    let slot = PassSlot::TransparentAlpha;
    let reserved = PassEntry::STOCK_MESH_ALPHA.occurrence();
    let occurrence = passes
        .iter()
        .filter(|pass| pass.slot == slot && pass.occurrence < reserved)
        .map(|pass| pass.occurrence)
        .max()
        .map_or(0, |last| last + 1);
    let occurrence =
        (occurrence < reserved)
            .then_some(occurrence)
            .ok_or(FrameError::UnsupportedEffect(
                "no available transparent alpha occurrence",
            ))?;
    let mut pass = PassDeclaration::nth(slot, occurrence);
    let (Some(mut color), Some(mut depth)) = (opaque.color.clone(), opaque.depth.clone()) else {
        return Err(FrameError::AttachmentContract(opaque.entry()));
    };
    color.load = AttachmentLoad::Load;
    depth.load = AttachmentLoad::Load;
    depth.read_only = true;
    let mut feature = FeaturePass::nth(slot, occurrence);
    feature.color_format = Some(color.format);
    feature.depth_format = Some(depth.format);
    feature.samples = color.samples;
    feature.reads.push(depth.resource);
    pass.color = Some(color);
    pass.depth = Some(depth);
    Ok((
        pass,
        FeatureDeclaration {
            passes: vec![feature],
            effects: Vec::new(),
        },
    ))
}

const _: () = worldrunner_render_post::assert_send_sync::<Feature>();
impl PreparedFeature for Feature {
    fn prepare(&mut self, context: &mut PrepareContext<'_>) -> Result<(), FrameError> {
        let target = PassTarget::of(context, self.entry)?;
        let signature = Signature {
            color: target.color_formats()[0],
            depth: target.depth_format().expect("planned depth"),
            samples: target.samples(),
        };
        let device = context.device();
        let mut resources = self.resources.write();
        let Resources { pipelines, slots } = &mut *resources;
        if pipelines
            .as_ref()
            .is_none_or(|pipelines| pipelines.signature != signature)
        {
            *pipelines = Some(Pipelines::new(device, signature));
        }
        let pipelines = pipelines.as_ref().expect("prepared pipelines");
        let slot = &mut slots[self.slot];
        let Slot {
            vertices: vertex_slot,
            camera: camera_slot,
            parameters: parameter_slot,
            _counted_vertices: counted_vertices,
            _counted_camera: counted_camera,
            _counted_parameters: counted_parameters,
        } = slot;
        let bytes = pack_vertices(&self.frame);
        let parameter_bytes = pack_parameters(&self.frame);
        let size = bytes.len() as u64;
        let publications = context.publications();
        let census = publications.authority().census();
        let vertices = reserve(
            device,
            census,
            ResourceClass::Mesh,
            vertex_slot,
            counted_vertices,
            size.next_power_of_two(),
            wgpu::BufferUsages::VERTEX,
        );
        let camera = reserve(
            device,
            census,
            ResourceClass::Uniform,
            camera_slot,
            counted_camera,
            CAMERA_BYTES,
            wgpu::BufferUsages::UNIFORM,
        );
        let parameters = reserve(
            device,
            census,
            ResourceClass::Uniform,
            parameter_slot,
            counted_parameters,
            parameter_bytes.len() as u64,
            wgpu::BufferUsages::STORAGE,
        );
        let depth = PassTarget::sampled_depth(context, self.entry)?;
        let bindings = pipelines.bind(device, &camera, &depth.sampled_view(), &parameters);
        context.upload_buffer(&vertices, 0, &bytes);
        context.upload_buffer(&parameters, 0, &parameter_bytes);
        let camera_bytes: Vec<u8> = self
            .camera
            .iter()
            .flat_map(glam::Mat4::to_cols_array)
            .flat_map(f32::to_le_bytes)
            .collect();
        context.upload_buffer(&camera, 0, &camera_bytes);
        self.draw = Some(Draw {
            vertices,
            bindings,
            hard: pipelines.hard.clone(),
            soft: pipelines.soft.clone(),
            line_hard: pipelines.line_hard.clone(),
            line_soft: pipelines.line_soft.clone(),
        });
        Ok(())
    }

    fn draw(
        &self,
        context: &DrawContext,
        pass: &mut wgpu::RenderPass<'_>,
    ) -> worldrunner_render_post::DrawRecord {
        debug_assert_eq!(self.entry, context.entry);
        let draw = self.draw.as_ref().expect("prepared world triangles");
        pass.set_bind_group(0, &draw.bindings, &[]);
        pass.set_vertex_buffer(0, draw.vertices.slice(..));
        for (index, mesh) in self.frame.draws().iter().enumerate() {
            let hard = matches!(mesh.material, WorldProceduralMaterial::AlphaDepthTested);
            let line = mesh.topology
                == worldrunner_render_plan::world_procedural::WorldProceduralTopology::LineList;
            pass.set_pipeline(match (hard, line) {
                (true, true) => &draw.line_hard,
                (false, true) => &draw.line_soft,
                (true, false) => &draw.hard,
                (false, false) => &draw.soft,
            });
            let instance = u32::try_from(index).expect("draw budget fits instance index");
            pass.draw(mesh.vertices.clone(), instance..instance + 1);
        }
        worldrunner_render_post::DrawRecord::none()
    }
}

fn reserve(
    device: &wgpu::Device,
    census: &worldrunner_render_gpu::census::MemoryCensus,
    class: ResourceClass,
    slot: &mut Option<wgpu::Buffer>,
    counted: &mut Option<CensusEntry>,
    size: u64,
    usage: wgpu::BufferUsages,
) -> wgpu::Buffer {
    if slot.as_ref().is_none_or(|buffer| buffer.size() < size) {
        let buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some(LABEL),
            size,
            usage: usage | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        *counted = Some(census.track_owned(class, LABEL, buffer.size()));
        *slot = Some(buffer);
    }
    slot.as_ref().expect("reserved stream buffer").clone()
}

fn pack_vertices(frame: &WorldProceduralFrame) -> Vec<u8> {
    let mut bytes = Vec::with_capacity(frame.vertices().len() * STRIDE);
    for vertex in frame.vertices() {
        bytes.extend(vertex.position_m.into_iter().flat_map(f32::to_le_bytes));
        bytes.extend(vertex.srgb_rgba);
        bytes.extend(vertex.uv.into_iter().flat_map(u16::to_le_bytes));
    }
    bytes
}

fn pack_parameters(frame: &WorldProceduralFrame) -> Vec<u8> {
    let parameter_bytes = usize::try_from(PARAMETER_BYTES).expect("parameter record fits usize");
    let mut bytes = Vec::with_capacity(frame.draws().len() * parameter_bytes);
    for draw in frame.draws() {
        let values = match draw.material {
            WorldProceduralMaterial::AlphaDepthTested
            | WorldProceduralMaterial::AlphaIgnoringDepth => {
                [0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0]
            }
            WorldProceduralMaterial::AlphaSoftOcclusion { fade_distance_m } => {
                [fade_distance_m, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0]
            }
            WorldProceduralMaterial::CellGrid {
                fade_distance_m,
                glow_opacity,
                glow_falloff,
                glow_feather,
                line_thickness_m,
                spacing_m,
                line_offset_m,
            } => [
                fade_distance_m,
                1.0,
                glow_opacity,
                glow_falloff,
                glow_feather,
                line_thickness_m,
                spacing_m,
                line_offset_m,
            ],
            WorldProceduralMaterial::EdgeGlow {
                fade_distance_m,
                glow_opacity,
                line_thickness,
                line_opacity,
            } => [
                fade_distance_m,
                2.0,
                glow_opacity,
                line_thickness,
                line_opacity,
                0.0,
                0.0,
                0.0,
            ],
        };
        bytes.extend(values.into_iter().flat_map(f32::to_le_bytes));
    }
    bytes
}

#[cfg(test)]
mod tests {
    use super::*;
    use worldrunner_render_post::{AttachmentDeclaration, ResourceRef, validate_frame};

    #[test]
    fn world_procedural_cpu_loads_opaque_products_after_other_transparent_entries() {
        let attachment = |name, format, load| AttachmentDeclaration {
            resource: ResourceRef::new(name),
            format,
            size: [16; 2],
            samples: 1,
            load,
            store: wgpu::StoreOp::Store,
            read_only: false,
        };
        let mut opaque = PassDeclaration::new(PassSlot::Opaque);
        opaque.color = Some(attachment(
            "test hdr",
            wgpu::TextureFormat::Rgba16Float,
            AttachmentLoad::ClearColor(wgpu::Color::BLACK),
        ));
        opaque.depth = Some(attachment(
            "test depth",
            wgpu::TextureFormat::Depth32Float,
            AttachmentLoad::ClearDepth(1.0),
        ));
        let mut earlier = PassDeclaration::nth(PassSlot::TransparentAlpha, 5);
        earlier.color = opaque.color.clone();
        earlier.color.as_mut().unwrap().load = AttachmentLoad::Load;
        let mut passes = vec![earlier, opaque];
        let (pass, feature) = schedule(&OpaqueRouting::new(&passes, None)).unwrap();
        let mut auxiliary = passes[1].clone();
        auxiliary.occurrence = 1;
        auxiliary.color.as_mut().unwrap().resource = ResourceRef::new("auxiliary color");
        auxiliary.depth.as_mut().unwrap().resource = ResourceRef::new("auxiliary depth");
        let mut with_auxiliary = passes.clone();
        with_auxiliary.insert(0, auxiliary);
        let (routed, inputs) = schedule(&OpaqueRouting::new(&with_auxiliary, Some(false))).unwrap();
        assert_eq!(routed.color, pass.color);
        assert_eq!(routed.depth, pass.depth);
        assert_eq!(inputs.passes[0].reads, feature.passes[0].reads);
        let stock = PassEntry::STOCK_MESH_ALPHA;
        let mut with_stock = passes.clone();
        let mut alpha = PassDeclaration::nth(stock.slot(), stock.occurrence());
        alpha.color = pass.color.clone();
        alpha.depth = pass.depth.clone();
        with_stock.push(alpha);
        let (procedural, _) = schedule(&OpaqueRouting::new(&with_stock, None)).unwrap();
        assert_eq!(procedural.entry(), pass.entry());
        with_stock.push(procedural);
        super::super::forward_order::forward_order(&mut with_stock, &[], &[], None).unwrap();
        assert_eq!(with_stock[2].entry(), pass.entry());
        assert_eq!(with_stock[3].entry(), stock);
        with_stock.push(PassDeclaration::nth(stock.slot(), stock.occurrence() - 1));
        assert!(matches!(
            schedule(&OpaqueRouting::new(&with_stock, None)),
            Err(FrameError::UnsupportedEffect(
                "no available transparent alpha occurrence"
            ))
        ));
        assert_eq!(pass.entry(), PassEntry::nth(PassSlot::TransparentAlpha, 6));
        assert_eq!(pass.color.as_ref().unwrap().load, AttachmentLoad::Load);
        let depth = pass.depth.as_ref().unwrap();
        assert!(depth.read_only);
        assert_eq!(depth.load, AttachmentLoad::Load);
        assert_eq!(feature.passes[0].reads, [depth.resource]);
        passes.push(pass);
        super::super::forward_order::forward_order(&mut passes, &[], &[], None).unwrap();
        assert_eq!(passes[0].slot, PassSlot::Opaque);
        assert_eq!(passes[1].occurrence, 5);
        assert_eq!(passes[2].occurrence, 6);
        assert_eq!(validate_frame(&passes, &[feature], &[]), Ok(()));
    }
}
