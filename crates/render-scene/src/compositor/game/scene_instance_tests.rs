use super::{GamePasses, GameScene};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

struct Receiver(usize);
#[derive(Debug)]
struct OtherReceiver;

impl GameScene for OtherReceiver {
    type Edit = ();

    fn publish(&self, _generation: u64, _edit: Self::Edit) {}
}

impl GameScene for Receiver {
    type Edit = usize;

    fn publish(&self, _generation: u64, _edit: Self::Edit) {}
}

#[test]
fn scene_instance_is_created_once_and_returns_the_registered_arc() {
    let calls = Arc::new(AtomicUsize::new(0));
    let factory_calls = Arc::clone(&calls);
    let passes = GamePasses::new().with_scene(move || {
        factory_calls.fetch_add(1, Ordering::SeqCst);
        Receiver(41)
    });
    let instance = passes.scene_instance().expect("registered scene");
    let actual = instance.scene::<Receiver>().expect("registered receiver");
    let repeated = instance
        .scene::<Receiver>()
        .expect("same registered receiver");
    assert_eq!(actual.0, 41);
    assert!(Arc::ptr_eq(&actual, &repeated));
    assert_eq!(calls.load(Ordering::SeqCst), 1);
}

#[test]
fn scene_instance_errors_name_missing_and_wrong_receiver_types() {
    let missing = GamePasses::new().scene_instance();
    assert!(missing.is_none());
    let instance = GamePasses::new()
        .with_scene(|| Receiver(1))
        .scene_instance()
        .unwrap();
    let error = instance.scene::<OtherReceiver>().unwrap_err().to_string();
    assert!(error.contains("another type"), "{error}");
}
