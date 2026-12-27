use super::{Draw, Instances, Named, Recorder, vertex_layout};
use crate::draw::mesh_arena::DeclaredDraw;
#[cfg(test)]
use std::cell::Cell;
use wgpu::Buffer;
use worldrunner_render_program::runtime::{BorrowedGeometry, PassCommands};

use crate::object::prepared::declared::{DeclaredSelector, DeclaredUnpackBinding};

#[cfg(test)]
thread_local! {
    static DECLARED_INDIRECT_DRAW: Cell<bool> = const { Cell::new(false) };
    static DECLARED_DRAW_COUNT: Cell<usize> = const { Cell::new(0) };
    static CASTER_DRAW_COUNT: Cell<usize> = const { Cell::new(0) };
}

#[cfg(test)]
pub(crate) fn take_declared_indirect_draw_for_test() -> bool {
    DECLARED_INDIRECT_DRAW.with(|drawn| drawn.replace(false))
}

#[cfg(test)]
pub(crate) fn take_declared_draw_count_for_test() -> usize {
    DECLARED_DRAW_COUNT.with(|draws| draws.replace(0))
}

/// Engine caster draws recorded since the last call, after joining.
#[cfg(test)]
pub(crate) fn take_caster_draw_count_for_test() -> usize {
    CASTER_DRAW_COUNT.with(|draws| draws.replace(0))
}

#[cfg(test)]
pub(crate) fn note_declared_draw_for_test() {
    DECLARED_DRAW_COUNT.with(|draws| draws.set(draws.get() + 1));
}

impl<P: PassCommands + ?Sized> Recorder<'_, P> {
    /// Records one draw: binds its pipeline and material when they changed and draws it over
    /// the buffers, which the pass sets when they differ from the ones it holds.
    pub(super) fn record(
        &mut self,
        draw: Draw,
        vertices: &Buffer,
        indices: &Buffer,
        instances: &Instances,
    ) {
        self.record_at(draw, vertices, indices, instances, None);
    }

    /// Records an indirect draw using the group's argument record.
    pub(super) fn record_indirect(
        &mut self,
        draw: Draw,
        vertices: &Buffer,
        indices: &Buffer,
        instances: &Instances,
        args: &Buffer,
        offset: u64,
    ) {
        self.record_at(draw, vertices, indices, instances, Some((args, offset)));
    }

    /// Records a direct or indirect draw with its selected vertex layout.
    fn record_at(
        &mut self,
        draw: Draw,
        vertices: &Buffer,
        indices: &Buffer,
        instances: &Instances,
        indirect: Option<(&Buffer, u64)>,
    ) {
        if let Some(declared) = draw.declared {
            if let Err(error) =
                self.record_declared(draw, declared, (vertices, indices), instances, indirect)
                && self.failure.is_none()
            {
                self.failure = Some(error);
            }
            return;
        }
        #[cfg(test)]
        if self.context.is_caster() {
            CASTER_DRAW_COUNT.with(|draws| draws.set(draws.get() + 1));
        }
        let index = draw.pipeline;
        #[cfg(test)]
        let index = index ^ self.mask;
        let (set_pipeline, set_material) = self.state.bind(index, draw.geometry, draw.material);
        if set_pipeline || set_material {
            let blend = self.transparent.then(|| {
                let blend = self
                    .objects
                    .blend(draw.material)
                    .expect("sorted blend material");
                self.context.blend(blend.kind, blend.depth_write)
            });
            let pipeline = self
                .objects
                .pipeline(
                    blend.as_ref().unwrap_or(self.context),
                    index,
                    draw.material,
                    draw.geometry,
                )
                .expect("the object program prepares against the layouts of its context");
            pipeline.bind(&mut self.pass);
            self.current = Some(pipeline);
        }
        let pipeline = self.current.as_ref().expect("a draw binds its pipeline");
        let skinned = draw.geometry.is_skinned();
        let previous = self.context.previous_transforms() && !skinned;
        let stream = if skinned {
            // A compacted view names its instances once for groups of both layouts, and a
            // static group before this one never set the skin slot.
            self.pass.named.instances = true;
            Some(
                instances
                    .skin
                    .as_ref()
                    .expect("a skinned level has a skin stream"),
            )
        } else if previous {
            Some(
                instances
                    .previous
                    .as_ref()
                    .expect("a pass that writes velocity tracks previous transforms"),
            )
        } else {
            None
        };
        let buffers: &[&Buffer] = match stream {
            Some(stream) => &[vertices, instances.placements(), stream],
            None => &[vertices, instances.placements()],
        };
        let indices = BorrowedGeometry::Indexed {
            buffer: indices,
            format: super::super::mesh_arena::INDEX_FORMAT,
            first: draw.indices.start,
            count: draw.indices.end - draw.indices.start,
            base_vertex: draw.base_vertex,
        };
        let result = match indirect {
            Some((args, offset)) => pipeline.draw_indirect(
                &mut self.pass,
                vertex_layout(previous, draw.geometry),
                buffers,
                indices,
                args,
                offset,
            ),
            None => pipeline.draw_borrowed(
                &mut self.pass,
                vertex_layout(previous, draw.geometry),
                buffers,
                indices,
                draw.instances,
            ),
        };
        result.expect("a selected range fits the buffers of the objects' vertex layout");
        self.pass.named = Named::default();
    }

    /// Records a declared-format draw through its game pipeline and unpack binding.
    fn record_declared(
        &mut self,
        draw: Draw,
        DeclaredDraw {
            format,
            selector,
            unpack_offset,
        }: DeclaredDraw,
        (vertices, indices): (&Buffer, &Buffer),
        instances: &Instances,
        indirect: Option<(&Buffer, u64)>,
    ) -> Result<(), worldrunner_render_program::error::ProgramError> {
        #[cfg(test)]
        DECLARED_INDIRECT_DRAW.with(|drawn| drawn.set(drawn.get() || indirect.is_some()));
        #[cfg(test)]
        note_declared_draw_for_test();

        self.bind_declared_pipeline(&draw, (format, selector))?;
        let skin = self.declared_skin_stream(draw.geometry.is_skinned(), instances)?;
        let pipeline = self.current.as_ref().ok_or(
            worldrunner_render_program::error::ProgramError::UnsupportedState {
                what: "a declared draw has no current pipeline",
            },
        )?;
        if let DeclaredUnpackBinding::Required(group) = &self.unpack {
            self.pass.set_bind_group(3, group, &[unpack_offset]);
        }
        let indices = BorrowedGeometry::Indexed {
            buffer: indices,
            format: super::super::mesh_arena::INDEX_FORMAT,
            first: draw.indices.start,
            count: draw.indices.end - draw.indices.start,
            base_vertex: draw.base_vertex,
        };
        let layout = self.objects.declared_choice_layout(format, selector.choice);
        let buffers: &[&Buffer] = match (&instances.current, skin) {
            (Some(current), Some(skin)) => &[vertices, current, skin],
            (Some(current), None) => &[vertices, current],
            (None, _) => &[vertices],
        };
        let result = match indirect {
            Some((args, indirect_offset)) => pipeline.draw_indirect(
                &mut self.pass,
                layout,
                buffers,
                indices,
                args,
                indirect_offset,
            ),
            None => {
                pipeline.draw_borrowed(&mut self.pass, layout, buffers, indices, draw.instances)
            }
        };
        result?;
        self.pass.named = Named::default();
        Ok(())
    }

    /// Binds the pipeline and unpack group of a declared draw when they changed, then the set 1
    /// of the instance group it draws. Two groups can share a pipeline and differ in that set.
    fn bind_declared_pipeline(
        &mut self,
        draw: &Draw,
        (format, selector): (u16, DeclaredSelector),
    ) -> Result<(), worldrunner_render_program::error::ProgramError> {
        let (set_pipeline, set_material) = self.state.bind_declared(
            draw.pipeline,
            draw.geometry,
            Some((format, selector)),
            draw.material,
        );
        if set_pipeline || set_material {
            let prepared = self.objects.declared_choice_pipeline(
                self.context,
                draw.pipeline,
                draw.material,
                format,
                selector,
            )?;
            prepared.pipeline.bind(&mut self.pass);
            self.current = Some(prepared.pipeline.clone());
            self.unpack = prepared.unpack.clone();
        }
        if let Some(group) = &self.group
            && let Some(set) = self.objects.group_set(self.context, draw.pipeline, group)?
        {
            set.bind(&mut self.pass);
        }
        Ok(())
    }

    fn declared_skin_stream<'b>(
        &mut self,
        skinned: bool,
        instances: &'b Instances,
    ) -> Result<Option<&'b Buffer>, worldrunner_render_program::error::ProgramError> {
        if !skinned {
            return Ok(None);
        }
        if self.context.previous_transforms() {
            return Err(
                worldrunner_render_program::error::ProgramError::UnsupportedState {
                    what: "skinned geometry in a pass that writes object motion",
                },
            );
        }
        self.pass.named.instances = true;
        instances.skin.as_ref().map(Some).ok_or(
            worldrunner_render_program::error::ProgramError::UnsupportedState {
                what: "a skinned declared draw has no skin stream",
            },
        )
    }
}
