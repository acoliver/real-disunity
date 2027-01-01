//! Test-only accessors of this module's types.

use super::*;

impl SceneGpu {
    /// Identities of game programs installed for each declared format, for refusal tests.
    pub(crate) fn installed_programs_for_test(
        &self,
    ) -> std::collections::BTreeMap<(u16, u16), usize> {
        self.objects.installed_programs()
    }

    /// The depth modes the declared G-buffer pipelines were built for. A pipeline missing at the
    /// draw is built there, so pixels alone do not show that the wrong mode was prepared.
    pub(crate) fn declared_gbuffer_depth_modes_for_test(
        &self,
    ) -> std::collections::BTreeSet<crate::renderer::depth::DepthMode> {
        self.objects.gbuffer_depth_modes()
    }

    /// Stable prepared-group identities, which include the resident record buffers.
    pub(crate) fn declared_group_identity_for_test(&self, id: u64) -> Option<usize> {
        self.objects
            .registered_groups()
            .groups
            .iter()
            .find(|group| group.group.id == id)
            .map(|group| std::sync::Arc::as_ptr(group) as usize)
    }

    /// A clone of the resident record buffer for a prepared group.
    pub(crate) fn declared_group_buffer_for_test(&self, id: u64) -> Option<wgpu::Buffer> {
        self.objects
            .registered_groups()
            .groups
            .iter()
            .find(|group| group.group.id == id)
            .and_then(|group| match &group.records {
                crate::object::prepared::declared::groups::PreparedGroupRecords::Resident(
                    buffer,
                ) => Some(buffer.resource()),
                crate::object::prepared::declared::groups::PreparedGroupRecords::Block(block) => {
                    Some(block.buffer().resource())
                }
                crate::object::prepared::declared::groups::PreparedGroupRecords::Empty => None,
            })
    }

    pub(crate) fn declared_group_list_for_test(
        &self,
    ) -> std::sync::Arc<crate::object::prepared::declared::ActiveGroups> {
        self.objects.registered_groups()
    }

    pub(crate) fn declared_group_list_identity_for_test(&self) -> usize {
        std::sync::Arc::as_ptr(&self.objects.registered_groups()) as usize
    }

    pub(crate) fn take_declared_indirect_draw_for_test() -> bool {
        super::record::take_declared_indirect_draw_for_test()
    }

    pub(crate) fn take_declared_draw_count_for_test() -> usize {
        super::record::take_declared_draw_count_for_test()
    }

    pub(crate) fn take_caster_draw_count_for_test() -> usize {
        super::record::take_caster_draw_count_for_test()
    }

    /// The group the object draws bind at set 0, for tests that record the objects into pass
    /// commands of their own.
    pub(crate) fn drawing_frame_group_for_test(&self) -> wgpu::BindGroup {
        self.drawing_frame_group()
    }

    /// The keys, as indices into `PipelineKey::ALL` after `mask`, that the camera view's
    /// selection draws now. It runs the walk a pass records and keeps each draw's pipeline.
    pub(crate) fn pipeline_keys_drawn(&self, mask: usize) -> std::collections::BTreeSet<usize> {
        let frame = self.drawing_uniform();
        let selection = self.select_objects(None, &frame);
        let mut sink = KeySink {
            mask,
            keys: std::collections::BTreeSet::new(),
        };
        self.record_selection::<false>(
            &mut sink,
            SelectionView {
                cascade: None,
                frame: &frame,
            },
            &selection.ranges,
        );
        sink.keys
    }

    /// The fragment entry point of every caster program that `cascade`'s selection draws with
    /// `context` (`None` for a program with no fragment stage), found as the pass finds it: the
    /// walk's draws, the index and material they record as, and the program that index names.
    /// Needs the scene's instance updates flushed.
    pub(crate) fn caster_fragment_entries(
        &self,
        context: &Context,
        cascade: ShadowCascade,
    ) -> std::collections::BTreeSet<Option<String>> {
        let frame = self.drawing_uniform();
        let selection = self.select_objects(Some(cascade), &frame);
        let mut sink = CasterSink {
            objects: &self.objects,
            context,
            drawn: std::collections::BTreeSet::new(),
        };
        self.record_stock_selection(
            &mut sink,
            SelectionView {
                cascade: Some(cascade),
                frame: &frame,
            },
            &selection.ranges,
        );
        let target = crate::terrain::program::RuntimeTarget {
            device: context.device(),
            authority: self.objects.authority(),
        };
        context.family().with_objects(target, |runtime| {
            sink.drawn
                .iter()
                .map(|&(index, geometry)| {
                    let program = context
                        .program_at(runtime, index, geometry)
                        .expect("a drawn caster has a program");
                    program
                        .fragment()
                        .map(|fragment| fragment.module().entry_point.clone())
                })
                .collect()
        })
    }

    /// [`draw_objects_prepared`](Self::draw_objects_prepared), sending pipeline index `i` to the
    /// pipeline of key `i ^ mask`.
    pub(crate) fn draw_objects_prepared_masked<P: PassCommands + ?Sized>(
        &self,
        pass: &mut P,
        frame_group: &wgpu::BindGroup,
        context: &Context,
        mask: usize,
    ) -> Result<DrawnObjects, worldrunner_render_post::FrameError> {
        let view = self.begin_objects(pass, frame_group, None);
        let mut scratch = self.sink_scratch.take();
        let mut sink =
            PreparedSink::new(pass, &self.objects, context, &mut scratch).with_mask(mask);
        let objects = self.record_stock_selection(
            &mut sink,
            SelectionView {
                cascade: None,
                frame: &view.frame,
            },
            &view.selection.ranges,
        );
        let result = sink.finish();
        self.sink_scratch.give(scratch);
        result
            .map(|groups| view.drawn(objects, groups))
            .map_err(super::recording_error("scene objects"))
    }
}

impl<P: PassCommands + ?Sized> PreparedSink<'_, P> {
    /// Sends pipeline index `i` to the pipeline of key `i ^ mask`.
    pub(in super::super) fn with_mask(mut self, mask: usize) -> Self {
        self.recorder.mask = mask;
        self
    }
}

impl DrawSink for KeySink {
    fn instances(&mut self, _: &Buffer, _: Option<&Buffer>, _: Option<&Buffer>) {}

    fn vertices(&mut self, _: &Buffer) {}

    fn indices(&mut self, _: &Buffer) {}

    fn draw(&mut self, draw: Draw) {
        self.keys.insert(draw.pipeline ^ self.mask);
    }
}

/// Collects the pipeline index of every draw, after a mask, without recording anything.
pub(crate) struct KeySink {
    pub(super) mask: usize,
    pub(super) keys: std::collections::BTreeSet<usize>,
}

/// Collects the pipeline index and vertex format every caster draw records as.
struct CasterSink<'a> {
    objects: &'a PreparedObjects,
    context: &'a Context,
    drawn: std::collections::BTreeSet<(usize, GeometryLayout)>,
}

impl DrawSink for CasterSink<'_> {
    fn instances(&mut self, _: &Buffer, _: Option<&Buffer>, _: Option<&Buffer>) {}

    fn vertices(&mut self, _: &Buffer) {}

    fn indices(&mut self, _: &Buffer) {}

    fn accepts(&self, material: usize) -> bool {
        self.objects.accepts(self.context, material)
    }

    fn draw(&mut self, draw: Draw) {
        let (index, _) = self.objects.recorded_as(
            self.context,
            draw.pipeline,
            draw.material,
            draw.uses_depth_only_pipeline(),
        );
        self.drawn.insert((index, draw.geometry));
    }
}
