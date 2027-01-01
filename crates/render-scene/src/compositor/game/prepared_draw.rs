//! Prepared game draws own the exact external group selected for their frame.
use super::external::GameExternalSet;
use super::pass_target::PassTarget;
use super::resources::GameResources;
use std::ops::Range;
use std::sync::Arc;
use worldrunner_render_post::{FrameError, PassEntry, PrepareContext};
use worldrunner_render_program::record::{DrawOffsets, ProgramPass};
use worldrunner_render_program::runtime::{
    ExternalGroup, GraphicsProgram, Import, ImportedDraw, ImportedGeometry, ImportedResource,
    ImportedVertexInput, PreparedProgramDraw,
};
use worldrunner_render_program::state::RenderState;

/// A prepared frame's draw and its own selected external group. The frame id rejects
/// recording a draw prepared for another frame.
pub struct ReadyDraw {
    pub(super) entry: PassEntry,
    /// Rejects carrying a draw prepared in an earlier frame.
    pub(super) frame: u64,
    pub(super) store: u64,
    pub(super) draw: Arc<PreparedProgramDraw>,
    pub(super) group: ExternalGroup,
}

impl ReadyDraw {
    /// The pass entry this draw was prepared for.
    pub fn entry(&self) -> PassEntry {
        self.entry
    }

    pub(super) fn record(&self, pass: &mut wgpu::RenderPass<'_>) {
        let mut recorder = ProgramPass::new(pass);
        recorder.bind_external(&self.group);
        recorder.record(&self.draw, &DrawOffsets::NONE);
    }
}

/// The geometry [`GameDraw::indexed`] declares through `GameResources`: vertex
/// buffers, an index buffer and the instance range.
pub struct IndexedGeometry {
    pub vertices: Vec<VertexInputDeclaration>,
    pub indices: IndexDeclaration,
    pub instances: Range<u32>,
}

/// One vertex buffer of an indexed draw: its handle, stride, step and attributes.
pub struct VertexInputDeclaration {
    pub buffer: super::resources::GameBuffer,
    pub stride: u64,
    pub step: wgpu::VertexStepMode,
    pub attributes: Vec<wgpu::VertexAttribute>,
}

/// The index buffer of an indexed draw: its handle, format and range.
pub struct IndexDeclaration {
    pub buffer: super::resources::GameBuffer,
    pub format: wgpu::IndexFormat,
    pub range: Range<u32>,
}

/// The geometry [`GameDraw::vertex_buffer`] declares through `GameResources`: vertex buffers
/// drawn without an index buffer, and the instance range.
pub struct VertexGeometry {
    /// The vertex buffers, in slot order.
    pub vertices: Vec<VertexInputDeclaration>,
    /// How the vertices form primitives.
    pub topology: wgpu::PrimitiveTopology,
    /// How many vertices each instance draws, starting at vertex zero.
    pub vertex_count: u32,
    /// The instances to draw.
    pub instances: Range<u32>,
}

/// Geometry and instance range held by a generation-owned draw.
pub struct GameDrawGeometry {
    /// The borrowed vertex buffers, in slot order.
    pub vertices: Vec<ImportedVertexInput>,
    /// How the vertices form primitives.
    pub topology: wgpu::PrimitiveTopology,
    /// The vertices or indices each instance draws.
    pub geometry: ImportedGeometry,
    /// The instances to draw.
    pub instances: Range<u32>,
}

/// A generation-owned program draw and external-group cache.
pub struct GameDraw {
    name: &'static str,
    resources: GameResources,
    program: GraphicsProgram,
    vertices: Vec<ImportedVertexInput>,
    topology: wgpu::PrimitiveTopology,
    geometry: ImportedGeometry,
    instances: Range<u32>,
    external: GameExternalSet,
    reads: Vec<(
        worldrunner_render_program::binding::EngineSemantic,
        worldrunner_render_post::ResourceRef,
    )>,
    cached: Option<(PassTarget, RenderState, Arc<PreparedProgramDraw>)>,
}

impl GameDraw {
    /// Creates a draw whose buffers and runtime resources belong to `resources`.
    fn new(
        name: &'static str,
        resources: GameResources,
        program: GraphicsProgram,
        geometry: GameDrawGeometry,
        layout: worldrunner_render_program::runtime::ExternalSet,
        base: Vec<Import>,
    ) -> Self {
        Self {
            name,
            resources,
            program,
            vertices: geometry.vertices,
            topology: geometry.topology,
            geometry: geometry.geometry,
            instances: geometry.instances,
            external: GameExternalSet::new(layout, base),
            cached: None,
            reads: Vec::new(),
        }
    }

    /// Maps external texture bindings to frame or target layers they sample. Frame or target
    /// textures must be mapped, except two the current frame lends: the stock shadow texture, and a
    /// snapshot the pass declares reading. Independent resident textures may also remain unmapped.
    /// Each entry stands for every mip the pass declares for that layer. Repeating a semantic maps
    /// each array layer.
    ///
    /// # Errors
    /// [`FrameError::FeaturePreparation`] when a semantic is missing, is not a texture binding,
    /// or repeats the same read layer.
    pub fn reading(
        mut self,
        reads: Vec<(
            worldrunner_render_program::binding::EngineSemantic,
            worldrunner_render_post::ResourceRef,
        )>,
    ) -> Result<Self, FrameError> {
        validate_reading(self.name, &self.external, &reads)?;
        self.reads = reads;
        Ok(self)
    }
    /// A fullscreen triangle draw with the supplied external set and base imports.
    ///
    /// # Errors
    /// [`FrameError::FeaturePreparation`] when the program declares external sets
    /// other than the one `layout` names, or a different layout at that set.
    pub fn fullscreen(
        name: &'static str,
        resources: GameResources,
        program: GraphicsProgram,
        layout: worldrunner_render_program::runtime::ExternalSet,
        base: Vec<Import>,
    ) -> Result<Self, FrameError> {
        check_external_layout(name, &program, &layout)?;
        Ok(Self::new(
            name,
            resources,
            program,
            GameDrawGeometry {
                vertices: Vec::new(),
                topology: wgpu::PrimitiveTopology::TriangleList,
                geometry: worldrunner_render_program::runtime::ImportedGeometry::Vertices {
                    first: 0,
                    count: 3,
                },
                instances: 0..1,
            },
            layout,
            base,
        ))
    }

    /// An indexed draw of `geometry`, declaring `vertices` and `indices` through
    /// `resources` and binding `layout` as the external set with `base` imports, for
    /// a program that declares exactly that one external set.
    ///
    /// # Errors
    /// [`GameResourceError`](super::resources::GameResourceError) for a foreign handle
    /// or a wrong buffer role, and [`FrameError::FeaturePreparation`] when the
    /// program declares external sets other than the one `layout` names, or a
    /// different layout at that set.
    pub fn indexed(
        name: &'static str,
        resources: GameResources,
        program: GraphicsProgram,
        geometry: IndexedGeometry,
        layout: worldrunner_render_program::runtime::ExternalSet,
        base: Vec<Import>,
    ) -> Result<Self, super::resources::GameResourceError> {
        check_external_layout(name, &program, &layout).map_err(|error| {
            super::resources::GameResourceError::Declaration {
                label: name.to_owned(),
                reason: error.to_string(),
            }
        })?;
        let vertices = geometry
            .vertices
            .into_iter()
            .map(|input| {
                resources.vertex_input(input.buffer, input.stride, input.step, input.attributes)
            })
            .collect::<Result<Vec<_>, _>>()?;
        let indices = resources.indices(
            geometry.indices.buffer,
            geometry.indices.format,
            geometry.indices.range,
        )?;
        Ok(Self::new(
            name,
            resources,
            program,
            GameDrawGeometry {
                vertices,
                topology: wgpu::PrimitiveTopology::TriangleList,
                geometry: worldrunner_render_program::runtime::ImportedGeometry::Indexed(indices),
                instances: geometry.instances,
            },
            layout,
            base,
        ))
    }

    /// A non-indexed draw with vertex buffers declared through `resources`.
    pub fn vertex_buffer(
        name: &'static str,
        resources: GameResources,
        program: GraphicsProgram,
        geometry: VertexGeometry,
        layout: worldrunner_render_program::runtime::ExternalSet,
        base: Vec<Import>,
    ) -> Result<Self, super::resources::GameResourceError> {
        check_external_layout(name, &program, &layout).map_err(|error| {
            super::resources::GameResourceError::Declaration {
                label: name.to_owned(),
                reason: error.to_string(),
            }
        })?;
        let vertices = geometry
            .vertices
            .into_iter()
            .map(|input| {
                resources.vertex_input(input.buffer, input.stride, input.step, input.attributes)
            })
            .collect::<Result<Vec<_>, _>>()?;
        Ok(Self::new(
            name,
            resources,
            program,
            GameDrawGeometry {
                vertices,
                topology: geometry.topology,
                geometry: ImportedGeometry::Vertices {
                    first: 0,
                    count: geometry.vertex_count,
                },
                instances: geometry.instances,
            },
            layout,
            base,
        ))
    }

    /// Prepares this draw for the exact target and state of `entry`.
    pub fn prepare(
        &mut self,
        context: &PrepareContext<'_>,
        entry: PassEntry,
        state: &RenderState,
        imports: &[Import],
    ) -> Result<ReadyDraw, FrameError> {
        let target = PassTarget::of(context, entry)?;
        check_depth_write(self.name, &target, state)?;
        check_external_textures(
            &ExternalTextureCheck {
                name: self.name,
                context,
                entry,
                binds: &self.reads,
                external: &self.external,
                resources: &self.resources,
                writes_depth: target.writes_depth(),
            },
            imports,
        )?;
        let group = self
            .external
            .resolve(&self.resources, imports)
            .map_err(|error| refusal(self.name, entry, &error.to_string()))?;
        let draw = self.prepare_draw(&target, state)?;
        Ok(ReadyDraw {
            entry,
            frame: context.frame_id(),
            store: self.resources.id(),
            draw,
            group,
        })
    }

    fn prepare_draw(
        &mut self,
        target: &PassTarget,
        state: &RenderState,
    ) -> Result<Arc<PreparedProgramDraw>, FrameError> {
        if let Some((cached_target, cached_state, draw)) = &self.cached
            && cached_target == target
            && cached_state == state
        {
            return Ok(draw.clone());
        }
        let draw = self
            .resources
            .runtime()
            .prepare_imported_draw(
                &ImportedDraw {
                    program: &self.program,
                    state,
                    vertex_inputs: &self.vertices,
                    bindings: &[],
                    imports: &[],
                    sets: &[],
                    topology: self.topology,
                    geometry: &self.geometry,
                    instances: self.instances.clone(),
                    owners: &[],
                },
                target
                    .signature()
                    .map_err(|error| refusal(self.name, target.entry(), &error.to_string()))?,
            )
            .map_err(|error| refusal(self.name, target.entry(), &error.to_string()))?;
        target.admit(self.name, &draw)?;
        let draw = Arc::new(draw);
        self.cached = Some((target.clone(), state.clone(), draw.clone()));
        Ok(draw)
    }
}

pub(super) struct ExternalTextureCheck<'a> {
    pub(super) name: &'static str,
    pub(super) context: &'a PrepareContext<'a>,
    pub(super) entry: PassEntry,
    pub(super) binds: &'a [(
        worldrunner_render_program::binding::EngineSemantic,
        worldrunner_render_post::ResourceRef,
    )],
    pub(super) external: &'a GameExternalSet,
    pub(super) resources: &'a GameResources,
    pub(super) writes_depth: bool,
}

pub(super) fn validate_reading(
    name: &'static str,
    external: &GameExternalSet,
    reads: &[(
        worldrunner_render_program::binding::EngineSemantic,
        worldrunner_render_post::ResourceRef,
    )],
) -> Result<(), FrameError> {
    for (index, (semantic, resource)) in reads.iter().enumerate() {
        let binding = external.layout().bindings.bindings.iter().find(|binding| {
            matches!(&binding.source, worldrunner_render_program::binding::BindingSource::Engine(name) if name == semantic)
        });
        let Some(binding) = binding else {
            return Err(FrameError::FeaturePreparation {
                feature: name,
                reason: format!("external layout has no binding for {semantic}"),
            });
        };
        if !matches!(
            binding.kind,
            worldrunner_render_program::binding::ResourceKind::Texture { .. }
        ) {
            return Err(FrameError::FeaturePreparation {
                feature: name,
                reason: format!("external binding {semantic} is not a texture"),
            });
        }
        if reads[..index].contains(&(semantic.clone(), *resource)) {
            return Err(FrameError::FeaturePreparation {
                feature: name,
                reason: format!("external binding {semantic} repeats a read layer"),
            });
        }
    }
    Ok(())
}

pub(super) fn check_external_textures(
    check: &ExternalTextureCheck<'_>,
    imports: &[Import],
) -> Result<(), FrameError> {
    let reads = check.context.sampled_reads(check.entry)?;
    let pass = check.context.pass(check.entry)?;
    for binding in &check.external.layout().bindings.bindings {
        let worldrunner_render_program::binding::BindingSource::Engine(semantic) = &binding.source
        else {
            continue;
        };
        check_external_binding(
            check,
            binding,
            check.external.effective_import(imports, semantic),
            reads,
            pass,
        )?;
    }
    Ok(())
}

fn check_external_binding(
    check: &ExternalTextureCheck<'_>,
    binding: &worldrunner_render_program::binding::ResourceBinding,
    import: Option<&Import>,
    reads: &[worldrunner_render_post::SampledRead],
    pass: &worldrunner_render_post::PassDeclaration,
) -> Result<(), FrameError> {
    let worldrunner_render_program::binding::BindingSource::Engine(semantic) = &binding.source
    else {
        return Ok(());
    };
    let Some(import) = import else {
        return missing_import(check, semantic);
    };
    if matches!(
        binding.kind,
        worldrunner_render_program::binding::ResourceKind::StorageImage { .. }
    ) && matches!(import.resource, ImportedResource::Texture(_))
    {
        return Err(refusal(
            check.name,
            check.entry,
            &format!("external binding {semantic} imports a storage texture"),
        ));
    }
    let ImportedResource::Texture(texture) = &import.resource else {
        return Ok(());
    };
    check_texture_binding(check, semantic, texture, reads, pass)
}

fn missing_import(
    check: &ExternalTextureCheck<'_>,
    semantic: &worldrunner_render_program::binding::EngineSemantic,
) -> Result<(), FrameError> {
    if check.binds.iter().any(|(mapped, _)| mapped == semantic) {
        Err(refusal(
            check.name,
            check.entry,
            &format!("external binding {semantic} has no effective import"),
        ))
    } else {
        Ok(())
    }
}

fn check_texture_binding(
    check: &ExternalTextureCheck<'_>,
    semantic: &worldrunner_render_program::binding::EngineSemantic,
    texture: &worldrunner_render_program::runtime::ImportedTexture,
    reads: &[worldrunner_render_post::SampledRead],
    pass: &worldrunner_render_post::PassDeclaration,
) -> Result<(), FrameError> {
    if attachment_aliases(check.context, pass, texture, check.writes_depth) {
        return Err(refusal(
            check.name,
            check.entry,
            &format!("external texture binding {semantic} aliases a writable attachment"),
        ));
    }
    let mapped: Vec<_> = check
        .binds
        .iter()
        .filter(|(mapped, _)| mapped == semantic)
        .map(|(_, resource)| *resource)
        .collect();
    if mapped.is_empty() {
        return check_unmapped_texture(check, semantic, texture, reads);
    }
    check_mapped_texture(check, semantic, texture, reads, &mapped)
}

fn check_unmapped_texture(
    check: &ExternalTextureCheck<'_>,
    semantic: &worldrunner_render_program::binding::EngineSemantic,
    texture: &worldrunner_render_program::runtime::ImportedTexture,
    reads: &[worldrunner_render_post::SampledRead],
) -> Result<(), FrameError> {
    let declared = reads.iter().any(|read| read.texture() == &texture.texture);
    let lent = check.resources.lends_current_shadow(&texture.texture)
        || (declared && check.resources.lends_current_snapshot(&texture.texture));
    let belongs = declared
        || check.resources.owns_target_texture(&texture.texture)
        || context_uses_texture(check.context, texture);
    if belongs && !lent {
        Err(refusal(
            check.name,
            check.entry,
            &format!(
                "external texture binding {semantic} belongs to this frame or target store and must be mapped"
            ),
        ))
    } else {
        Ok(())
    }
}

fn check_mapped_texture(
    check: &ExternalTextureCheck<'_>,
    semantic: &worldrunner_render_program::binding::EngineSemantic,
    texture: &worldrunner_render_program::runtime::ImportedTexture,
    reads: &[worldrunner_render_post::SampledRead],
    mapped: &[worldrunner_render_post::ResourceRef],
) -> Result<(), FrameError> {
    let Some(cells) = super::sampled::mapped_cells(reads, mapped) else {
        return Err(refusal(
            check.name,
            check.entry,
            &format!("external binding {semantic} names a layer the pass does not read"),
        ));
    };
    if super::sampled::lends_exactly(texture, &cells) {
        Ok(())
    } else {
        Err(refusal(
            check.name,
            check.entry,
            &format!(
                "external texture binding {semantic} does not match its declared sampled read"
            ),
        ))
    }
}

fn context_uses_texture(
    context: &PrepareContext<'_>,
    texture: &worldrunner_render_program::runtime::ImportedTexture,
) -> bool {
    context.passes().iter().any(|pass| {
        pass.color
            .iter()
            .chain(&pass.additional_colors)
            .chain(pass.depth.iter())
            .any(|attachment| {
                context
                    .resource(attachment.resource)
                    .is_ok_and(|view| view.texture() == &texture.texture)
            })
            || context
                .sampled_reads(pass.entry())
                .is_ok_and(|reads| reads.iter().any(|read| read.texture() == &texture.texture))
            || pass.storage_writes().iter().any(|write| {
                context
                    .resource(write.resource)
                    .is_ok_and(|view| view.texture() == &texture.texture)
            })
    })
}

fn attachment_aliases(
    context: &PrepareContext<'_>,
    pass: &worldrunner_render_post::PassDeclaration,
    texture: &worldrunner_render_program::runtime::ImportedTexture,
    writes_depth: bool,
) -> bool {
    let overlaps = |resource: worldrunner_render_post::ResourceRef| {
        context.resource(resource).is_ok_and(|view| {
            view.texture() == &texture.texture
                && texture.range.mips.contains(&resource.mip)
                && texture.range.layers.contains(&resource.layer)
        })
    };
    pass.color
        .iter()
        .chain(&pass.additional_colors)
        .any(|attachment| overlaps(attachment.resource))
        || writes_depth
            && pass
                .depth
                .as_ref()
                .is_some_and(|depth| overlaps(depth.resource))
}

pub(super) fn refusal(name: &'static str, entry: PassEntry, reason: &str) -> FrameError {
    FrameError::FeaturePreparation {
        feature: name,
        reason: format!("pass {entry}: {reason}"),
    }
}

/// Refuses a state that writes depth or stencil the live pass attaches read-only, or
/// that writes depth the pass attaches no depth for.
pub(super) fn check_depth_write(
    name: &'static str,
    target: &PassTarget,
    state: &RenderState,
) -> Result<(), FrameError> {
    if state.depth.as_ref().is_some_and(|depth| depth.write) && !target.writes_depth() {
        return Err(refusal(
            name,
            target.entry(),
            "the draw writes depth the pass attaches read-only or not at all",
        ));
    }
    if state
        .stencil
        .as_ref()
        .is_some_and(|stencil| stencil.ops.write_mask != 0)
    {
        if target
            .depth_format()
            .is_none_or(|format| !format.has_stencil_aspect())
        {
            return Err(refusal(
                name,
                target.entry(),
                "the draw writes stencil the pass attaches no stencil for",
            ));
        }
        if !target.writes_depth() {
            return Err(refusal(
                name,
                target.entry(),
                "the draw writes stencil the pass attaches depth read-only",
            ));
        }
    }
    Ok(())
}

/// The program must declare exactly the one external set `layout` names, with the
/// layout the draw lends. A program that declares no set, a different set, or two
/// sets cannot take the group this draw binds.
pub(super) fn check_external_layout(
    name: &'static str,
    program: &GraphicsProgram,
    layout: &worldrunner_render_program::runtime::ExternalSet,
) -> Result<(), FrameError> {
    let refuse = |reason: String| FrameError::FeaturePreparation {
        feature: name,
        reason,
    };
    if program.external_sets() != [layout.set] {
        return Err(refuse(format!(
            "the program declares external sets {:?}, not only set {}",
            program.external_sets(),
            layout.set
        )));
    }
    if program
        .set_layout(layout.set)
        .is_none_or(|own| !same_layout(own, &layout.layout))
    {
        return Err(refuse(format!(
            "the program's layout for set {} differs from the lent layout",
            layout.set
        )));
    }
    Ok(())
}

fn same_layout(a: &wgpu::BindGroupLayout, b: &wgpu::BindGroupLayout) -> bool {
    std::ptr::eq(a, b) || format!("{a:?}") == format!("{b:?}")
}

#[cfg(test)]
#[path = "prepared_draw_tests.rs"]
mod tests;
