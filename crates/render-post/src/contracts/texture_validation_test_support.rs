//! Count texture overlap and binding coverage probes in debug test binaries.

use std::cell::Cell;

thread_local! {
    static PROBES: Cell<Option<usize>> = const { Cell::new(None) };
}

/// Measures the texture validation probes performed by `validate` on this thread.
/// Counts candidate comparisons and indexed subresource checks, excluding version validation.
pub fn measure_texture_validation<T>(validate: impl FnOnce() -> T) -> (T, usize) {
    struct Reset;
    impl Drop for Reset {
        fn drop(&mut self) {
            PROBES.set(None);
        }
    }

    assert!(
        PROBES.get().is_none(),
        "nested texture validation measurement"
    );
    PROBES.set(Some(0));
    let _reset = Reset;
    let result = validate();
    let Some(probes) = PROBES.get() else {
        panic!("measurement remains active until validation returns");
    };
    (result, probes)
}

pub(super) fn probe() {
    if let Some(count) = PROBES.get() {
        PROBES.set(Some(count + 1));
    }
}
