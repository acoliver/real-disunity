//! Draws over resources another owner already created: imported bindings, borrowed vertex and
//! index buffers and an instance range.
//!
//! The runtime's own buffers and textures are created by handle and counted against its budget.
//! A renderer that already holds its geometry and textures should not copy them in. It lends
//! them to one draw instead, and keeps its own accounting. Nothing lent is counted by the
//! runtime, so a lent resource adds nothing to [`live_bytes`](crate::runtime::ProgramRuntime::live_bytes)
//! and a lender that wants it counted does that in its own budget.
//!
//! A lent resource must outlive every frame that records the draw. The wgpu handles in a draw
//! are reference counted and wgpu keeps a resource alive while a recorded command needs it.
//! What the lender keeps besides is the draw's `owners`: values the draw holds and every frame
//! that [`retain`](crate::runtime::PreparedProgramDraw::retain)s the draw holds in turn, through
//! the frame-owner mechanism the runtime's own resources use, until that frame is cancelled,
//! dropped or completed on the GPU.

use std::ops::Range;

use worldrunner_render_post::contracts::TextureRange;

use crate::batch::{GeometryDraw, VertexLayoutId};
use crate::binding::EngineSemantic;
use crate::error::ProgramError;
use crate::packet::{
    Bound, PipelineRequest, PreparedGeometry, PreparedProgramDraw, RecordableDraw, TargetSignature,
    VertexLayout, instance_end,
};
use crate::primitive::Primitive;
use crate::program::GraphicsProgram;
use crate::range::{Extent, Fetch, check_extent};
use crate::resources::{BoundResource, Keepalive, Pins};
use crate::runtime::ProgramRuntime;
use crate::set::{PreparedSet, held_by};
use crate::state::RenderState;

/// A texture and the view of it a binding reads. The texture tells the runtime the format and
/// sample count to check the binding against, and `dimension` and `range` are how `view` was
/// made, which a view cannot be asked.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ImportedTexture {
    pub texture: wgpu::Texture,
    pub view: wgpu::TextureView,
    pub dimension: wgpu::TextureViewDimension,
    /// The mips, layers and aspect `view` covers. Two bindings of one texture in a dispatch or
    /// draw conflict only where their ranges overlap, and a storage image writes only its range.
    pub range: TextureRange,
}

impl ImportedTexture {
    /// The default view of `texture`, which is 2D for one layer and a 2D array for several.
    #[must_use]
    pub fn whole(texture: wgpu::Texture, view: wgpu::TextureView) -> Self {
        let dimension = default_dimension(&texture);
        Self {
            range: whole_range(&texture),
            texture,
            view,
            dimension,
        }
    }
}

/// Every mip, layer and aspect of `texture`: the range of a view made without a range, and the
/// range assumed for a view whose owner does not state one. A 3D texture has one layer.
#[must_use]
pub fn whole_range(texture: &wgpu::Texture) -> TextureRange {
    let layers = if texture.dimension() == wgpu::TextureDimension::D2 {
        texture.depth_or_array_layers()
    } else {
        1
    };
    TextureRange {
        mips: 0..texture.mip_level_count(),
        layers: 0..layers,
        aspect: wgpu::TextureAspect::All,
    }
}

/// The dimension of a texture's default view: 3D for a 3D texture, else 2D for one layer and a
/// 2D array for several.
pub(crate) fn default_dimension(texture: &wgpu::Texture) -> wgpu::TextureViewDimension {
    if texture.dimension() == wgpu::TextureDimension::D3 {
        wgpu::TextureViewDimension::D3
    } else if texture.depth_or_array_layers() > 1 {
        wgpu::TextureViewDimension::D2Array
    } else {
        wgpu::TextureViewDimension::D2
    }
}

/// A buffer, texture view or sampler an owner lends to a draw. Two are equal when they lend the
/// same wgpu objects (wgpu compares handles by identity) the same way.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ImportedResource {
    /// The whole buffer.
    Buffer(wgpu::Buffer),
    /// `size` bytes of `buffer` from `offset`.
    BufferRange {
        buffer: wgpu::Buffer,
        offset: u64,
        size: u64,
    },
    Texture(ImportedTexture),
    Sampler(wgpu::Sampler),
}

impl ImportedResource {
    pub(crate) fn describe(&self) -> &'static str {
        match self {
            Self::Buffer(_) => "an imported buffer",
            Self::BufferRange { .. } => "an imported buffer range",
            Self::Texture(_) => "an imported texture",
            Self::Sampler(_) => "an imported sampler",
        }
    }
}

/// A resource lent to the binding that the program sources from `semantic`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Import {
    pub semantic: EngineSemantic,
    pub resource: ImportedResource,
}

impl Import {
    #[must_use]
    pub fn buffer(semantic: EngineSemantic, buffer: wgpu::Buffer) -> Self {
        Self {
            semantic,
            resource: ImportedResource::Buffer(buffer),
        }
    }

    /// `size` bytes of `buffer` from `offset`, for a binding that reads a slice of a larger
    /// buffer: one record of a table, one frame of a ring.
    #[must_use]
    pub fn buffer_range(
        semantic: EngineSemantic,
        buffer: wgpu::Buffer,
        offset: u64,
        size: u64,
    ) -> Self {
        Self {
            semantic,
            resource: ImportedResource::BufferRange {
                buffer,
                offset,
                size,
            },
        }
    }

    /// A texture bound through its default view: 2D for a texture of one layer and a 2D array
    /// for one of several. Use [`texture_array`](Self::texture_array) or
    /// [`texture_view`](Self::texture_view) for any other view.
    #[must_use]
    pub fn texture(
        semantic: EngineSemantic,
        texture: wgpu::Texture,
        view: wgpu::TextureView,
    ) -> Self {
        Self {
            semantic,
            resource: ImportedResource::Texture(ImportedTexture::whole(texture, view)),
        }
    }

    /// A view of `texture` made as a 2D array, whatever number of layers the texture or the view
    /// has: for a binding the shader declares as `texture_2d_array`.
    #[must_use]
    pub fn texture_array(
        semantic: EngineSemantic,
        texture: wgpu::Texture,
        view: wgpu::TextureView,
    ) -> Self {
        Self::texture_view(semantic, texture, view, wgpu::TextureViewDimension::D2Array)
    }

    /// A view of `texture` made with `dimension`, such as one layer of an array as `D2`, a cube
    /// or a 3D texture. A `dimension` that is not how `view` was made is wgpu's to refuse when
    /// the group is created, which surfaces as `ProgramError::Gpu`. The view is taken to cover
    /// the whole texture; [`texture_range`](Self::texture_range) states a narrower one.
    #[must_use]
    pub fn texture_view(
        semantic: EngineSemantic,
        texture: wgpu::Texture,
        view: wgpu::TextureView,
        dimension: wgpu::TextureViewDimension,
    ) -> Self {
        let range = whole_range(&texture);
        Self::texture_range(semantic, texture, view, dimension, range)
    }

    /// A view of `texture` made with `dimension` over the subresources `range`, such as one mip
    /// of one layer. The runtime binds other views of the same texture beside it in one dispatch
    /// or draw when their ranges do not overlap, and counts a storage image's writes as its range
    /// alone. A `range` that is not how `view` was made makes those checks wrong, as a wrong
    /// `dimension` does.
    #[must_use]
    pub fn texture_range(
        semantic: EngineSemantic,
        texture: wgpu::Texture,
        view: wgpu::TextureView,
        dimension: wgpu::TextureViewDimension,
        range: TextureRange,
    ) -> Self {
        Self {
            semantic,
            resource: ImportedResource::Texture(ImportedTexture {
                texture,
                view,
                dimension,
                range,
            }),
        }
    }

    #[must_use]
    pub fn sampler(semantic: EngineSemantic, sampler: wgpu::Sampler) -> Self {
        Self {
            semantic,
            resource: ImportedResource::Sampler(sampler),
        }
    }
}

/// A borrowed vertex buffer and how the vertex stage reads it.
#[derive(Clone, Debug)]
pub struct ImportedVertexInput {
    pub buffer: wgpu::Buffer,
    pub stride: u64,
    pub step: wgpu::VertexStepMode,
    /// The shader locations the buffer feeds, with formats and byte offsets.
    pub attributes: Vec<wgpu::VertexAttribute>,
}

/// A borrowed index buffer and the indices a draw reads.
#[derive(Clone, Debug)]
pub struct ImportedIndices {
    pub buffer: wgpu::Buffer,
    pub format: wgpu::IndexFormat,
    pub first: u32,
    pub count: u32,
    pub base_vertex: i32,
}

/// Which vertices a draw over borrowed buffers reads.
#[derive(Clone, Debug)]
pub enum ImportedGeometry {
    Vertices { first: u32, count: u32 },
    Indexed(ImportedIndices),
}

/// Which vertices a one-shot draw reads, with its index buffer borrowed rather than held.
///
/// It is [`ImportedGeometry`] for a caller that records a draw once and keeps nothing, so that
/// naming the index buffer costs no reference count.
#[derive(Clone, Copy, Debug)]
pub enum BorrowedGeometry<'a> {
    Vertices {
        first: u32,
        count: u32,
    },
    Indexed {
        buffer: &'a wgpu::Buffer,
        format: wgpu::IndexFormat,
        first: u32,
        count: u32,
        base_vertex: i32,
    },
}

impl<'a> From<&'a ImportedGeometry> for BorrowedGeometry<'a> {
    fn from(geometry: &'a ImportedGeometry) -> Self {
        match geometry {
            ImportedGeometry::Vertices { first, count } => Self::Vertices {
                first: *first,
                count: *count,
            },
            ImportedGeometry::Indexed(indices) => Self::Indexed {
                buffer: &indices.buffer,
                format: indices.format,
                first: indices.first,
                count: indices.count,
                base_vertex: indices.base_vertex,
            },
        }
    }
}

impl<'a> From<&'a PreparedGeometry> for BorrowedGeometry<'a> {
    fn from(geometry: &'a PreparedGeometry) -> Self {
        match geometry {
            PreparedGeometry::Vertices { first, count } => Self::Vertices {
                first: *first,
                count: *count,
            },
            PreparedGeometry::Indexed {
                buffer,
                format,
                first,
                count,
                base_vertex,
            } => Self::Indexed {
                buffer,
                format: *format,
                first: *first,
                count: *count,
                base_vertex: *base_vertex,
            },
        }
    }
}

impl BorrowedGeometry<'_> {
    /// What the draw reads, for the range checks.
    pub(crate) fn extent(self) -> Extent {
        match self {
            Self::Vertices { first, count } => Extent::Vertices { first, count },
            Self::Indexed {
                buffer,
                format,
                first,
                count,
                base_vertex,
            } => Extent::Indexed {
                buffer_len: buffer.size(),
                format,
                first,
                count,
                base_vertex,
            },
        }
    }
}

/// One draw of primitives over resources lent to it.
///
/// `imports` fill the bindings the program sources from an engine semantic, `bindings` fill the
/// ones that name runtime handles, `vertex_inputs` and the geometry's index buffer are borrowed,
/// `topology` is how the geometry's vertices join into primitives, and `instances` is the range
/// of instances drawn. An instance-rate vertex buffer must hold as many strides as the range's
/// end. `owners` are held by the draw and by every frame that retains it.
#[derive(Clone)]
pub struct ImportedDraw<'a> {
    pub program: &'a GraphicsProgram,
    pub state: &'a RenderState,
    pub vertex_inputs: &'a [ImportedVertexInput],
    pub bindings: &'a [BoundResource],
    pub imports: &'a [Import],
    /// Sets prepared ahead of this draw. The draw builds no group for a set it is given one for.
    pub sets: &'a [&'a PreparedSet],
    /// A strip read through indices restarts at the largest value of the indices' format.
    pub topology: wgpu::PrimitiveTopology,
    pub geometry: &'a ImportedGeometry,
    pub instances: Range<u32>,
    pub owners: &'a [Keepalive],
}

impl ProgramRuntime {
    /// Prepares `draw` for passes with the attachments of `signature`.
    ///
    /// The state describes each of the signature's colour attachments, and a colour attachment
    /// the fragment stage does not write has an empty write mask. Everything that can fail is
    /// checked here: recording the draw only sets state.
    ///
    /// # Errors
    /// Fails on a binding with no import, an import no binding takes or one given twice, an
    /// import that is not the kind of resource its binding is or a buffer smaller than the
    /// shader needs, a state that does not describe the signature's attachments, a depth bias
    /// on a topology of points or lines, an instance range that ends before it starts, geometry
    /// that runs past a borrowed buffer, a lost device or a GPU validation error.
    pub fn prepare_imported_draw(
        &mut self,
        draw: &ImportedDraw<'_>,
        signature: TargetSignature,
    ) -> Result<PreparedProgramDraw, ProgramError> {
        self.authority.check_device()?;
        let colors = draw
            .state
            .check_targets(signature.color_count(), signature.samples())?;
        check_instance_range(&draw.instances)?;
        check_vertex_fetches(draw)?;
        let layouts: Vec<_> = draw
            .vertex_inputs
            .iter()
            .map(|input| VertexLayout {
                stride: input.stride,
                step: input.step,
                attributes: &input.attributes,
            })
            .collect();
        let pipeline = self.render_pipeline(&PipelineRequest {
            program: draw.program,
            state: draw.state,
            layouts: &layouts,
            signature,
            colors: &colors,
            primitive: Primitive::new(draw.topology, index_format(draw.geometry)),
        })?;
        let groups = self.bind_groups_sharing(
            &draw.program.gpu,
            (draw.bindings, &[], draw.imports),
            draw.sets,
        )?;
        let shares = self.binding_shares(draw.bindings)?;
        let recordable = RecordableDraw {
            bound: Bound {
                signature,
                pipeline,
                groups,
                external: draw.program.gpu.external_sets.clone(),
            },
            geometry: GeometryDraw::from_parts(
                VertexLayoutId::of(&layouts),
                draw.vertex_inputs
                    .iter()
                    .map(|input| input.buffer.clone())
                    .collect(),
                prepared_geometry(draw.geometry),
                draw.instances.clone(),
            ),
        };
        self.counters.draw_prepared();
        Ok(PreparedProgramDraw {
            pins: Pins::borrowing(&self.authority, shares, held_by(draw.owners, draw.sets)),
            draw: recordable,
            textures: lent_textures(draw.imports),
        })
    }
}

fn check_instance_range(instances: &Range<u32>) -> Result<(), ProgramError> {
    if instances.start > instances.end {
        return Err(ProgramError::InstanceRange {
            start: instances.start,
            end: instances.end,
        });
    }
    Ok(())
}

fn check_vertex_fetches(draw: &ImportedDraw<'_>) -> Result<(), ProgramError> {
    let fetches: Vec<_> = draw
        .vertex_inputs
        .iter()
        .map(|input| Fetch {
            stride: input.stride,
            step: input.step,
            attributes: &input.attributes,
            len: input.buffer.size(),
        })
        .collect();
    check_extent(
        fetches.iter().copied(),
        BorrowedGeometry::from(draw.geometry).extent(),
        instance_end(&draw.instances),
    )
}

fn index_format(geometry: &ImportedGeometry) -> Option<wgpu::IndexFormat> {
    match geometry {
        ImportedGeometry::Vertices { .. } => None,
        ImportedGeometry::Indexed(indices) => Some(indices.format),
    }
}

pub(crate) fn prepared_geometry(geometry: &ImportedGeometry) -> PreparedGeometry {
    match geometry {
        ImportedGeometry::Vertices { first, count } => PreparedGeometry::Vertices {
            first: *first,
            count: *count,
        },
        ImportedGeometry::Indexed(indices) => PreparedGeometry::Indexed {
            buffer: indices.buffer.clone(),
            format: indices.format,
            first: indices.first,
            count: indices.count,
            base_vertex: indices.base_vertex,
        },
    }
}

/// The textures `imports` lend, with the semantic each sources, in import order.
fn lent_textures(imports: &[Import]) -> Vec<(EngineSemantic, ImportedTexture)> {
    imports
        .iter()
        .filter_map(|import| match &import.resource {
            ImportedResource::Texture(texture) => Some((import.semantic.clone(), texture.clone())),
            _ => None,
        })
        .collect()
}

impl PreparedProgramDraw {
    /// The texture an import lent to the binding sourced from `semantic`, as the draw was
    /// prepared with it: the texture, the view's dimension and the range it covers. `None` when
    /// no import lent a texture for `semantic`, which includes a binding a prepared set supplies.
    /// A pass that checks what a kept draw samples compares this with what the frame resolved.
    #[must_use]
    pub fn imported_texture(&self, semantic: &EngineSemantic) -> Option<&ImportedTexture> {
        self.textures
            .iter()
            .find(|(lent, _)| lent == semantic)
            .map(|(_, texture)| texture)
    }

    /// Every texture the draw's imports lent, with the semantic each sources, in import order.
    pub fn imported_textures(&self) -> impl Iterator<Item = (&EngineSemantic, &ImportedTexture)> {
        self.textures
            .iter()
            .map(|(semantic, texture)| (semantic, texture))
    }
}
