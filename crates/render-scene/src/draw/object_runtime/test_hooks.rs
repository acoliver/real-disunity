//! Test-only accessors of this module's types.

use super::*;

impl SceneGpu {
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

    /// [`draw_objects_prepared`](Self::draw_objects_prepared), sending pipeline index `i` to the
    /// pipeline of key `i ^ mask`.
    pub(crate) fn draw_objects_prepared_masked<P: PassCommands + ?Sized>(
        &self,
        pass: &mut P,
        frame_group: &wgpu::BindGroup,
        context: &Context,
        mask: usize,
    ) -> DrawnObjects {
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
        sink.finish();
        self.sink_scratch.give(scratch);
        view.drawn(objects)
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
