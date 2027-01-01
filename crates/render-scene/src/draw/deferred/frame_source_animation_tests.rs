use super::*;
use crate::draw::deferred::frame_source_tests::{TestPoses, test_frame};
use std::sync::Arc;

struct TimeSource(std::time::Duration, std::sync::atomic::AtomicUsize);

impl DeclaredFrameSource for TimeSource {
    fn select(&self, view: &DeclaredFrameView<'_>) -> Result<DeclaredFrame, FrameError> {
        self.1.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        assert_eq!(view.animation_time, self.0);
        Ok(DeclaredFrame {
            groups: Vec::new(),
            constants: Vec::new(),
        })
    }
}

#[test]
fn declared_frame_view_keeps_submillisecond_selected_time() {
    let selected = std::time::Duration::from_nanos(12_345_678);
    let source = Arc::new(TimeSource(selected, std::sync::atomic::AtomicUsize::new(0)));
    let source_trait: Arc<dyn DeclaredFrameSource> = source.clone();
    let deferred = Deferred::with_slot(
        DeferredRoute::new(vec![("colour", wgpu::TextureFormat::Rgba8Unorm)])
            .with_group_source(source_trait),
        &DeferredSlot::default(),
    );
    let mut camera = test_frame(0);
    camera.selected_animation_time = Some(selected);
    deferred
        .select_groups(&camera, &TestPoses { start: 0 })
        .unwrap();
    assert_eq!(source.1.load(std::sync::atomic::Ordering::SeqCst), 1);
}

#[test]
fn declared_frame_view_uses_uniform_time_without_selection() {
    let time = std::time::Duration::from_millis(27);
    let source = Arc::new(TimeSource(time, std::sync::atomic::AtomicUsize::new(0)));
    let source_trait: Arc<dyn DeclaredFrameSource> = source.clone();
    let deferred = Deferred::with_slot(
        DeferredRoute::new(vec![("colour", wgpu::TextureFormat::Rgba8Unorm)])
            .with_group_source(source_trait),
        &DeferredSlot::default(),
    );
    let mut camera = test_frame(0);
    camera.animation_time_milliseconds = 27;
    deferred
        .select_groups(&camera, &TestPoses { start: 0 })
        .unwrap();
    assert_eq!(source.1.load(std::sync::atomic::Ordering::SeqCst), 1);
}
