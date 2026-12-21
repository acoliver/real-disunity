use super::*;

pub(super) fn assert_pending_submission_cleanup(mut renderer: Renderer, window: Arc<Window>) {
    let window_weak = Arc::downgrade(&window);
    drop(window);
    assert!(
        window_weak.upgrade().is_some(),
        "the surface keeps its window while it lives"
    );
    let admitted = renderer
        .execution
        .acquire(
            &renderer.context,
            super::super::execution::SurfaceOutput::Drawable,
        )
        .unwrap()
        .expect("native surface must admit a frame");
    let frame = admitted.output;
    assert!(frame.presents, "a native surface frame presents");
    let ready = super::super::execution::ReadyFrame {
        admission: admitted.admission,
        frame,
    };
    let mut encoder = renderer
        .context
        .device()
        .create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
    {
        let output = ready
            .frame
            .texture
            .create_view(&wgpu::TextureViewDescriptor::default());
        let _pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: &output,
                resolve_target: None,
                depth_slice: None,
                ops: wgpu::Operations {
                    load: wgpu::LoadOp::Clear(wgpu::Color::BLACK),
                    store: wgpu::StoreOp::Store,
                },
            })],
            ..Default::default()
        });
    }
    let commands = encoder.finish();
    let (acknowledged, complete) = std::sync::mpsc::channel();
    let ticket = renderer.execution.surface_mut().submit_with_completion(
        ready,
        commands,
        &renderer.context,
        move |callback| acknowledged.send(callback).unwrap(),
    );
    // Finish GPU work but withhold the completion acknowledgment through production cleanup.
    ticket.wait(renderer.context.device()).unwrap();
    assert!(!ticket.is_complete());
    drop(renderer);
    assert!(
        window_weak.upgrade().is_none(),
        "surface must release its window"
    );
    assert!(
        !ticket.is_complete(),
        "cleanup must not dispatch completion"
    );
    complete.try_recv().unwrap()();
    assert!(ticket.is_complete());
}
