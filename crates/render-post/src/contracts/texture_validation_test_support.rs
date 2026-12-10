//! Count texture overlap and binding coverage probes in debug test binaries.

use std::cell::Cell;

thread_local! {
    static PROBES: Cell<Option<usize>> = const { Cell::new(None) };
    static LAYOUT_PROBES: Cell<Option<usize>> = const { Cell::new(None) };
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
    (result, PROBES.get().unwrap())
}

pub(super) fn probe() {
    if let Some(count) = PROBES.get() {
        PROBES.set(Some(count + 1));
    }
}

/// Measures layout-limit evaluations performed by `build` on this thread.
#[cfg(debug_assertions)]
pub fn measure_layout_limits<T>(build: impl FnOnce() -> T) -> (T, usize) {
    struct Reset;
    impl Drop for Reset {
        fn drop(&mut self) {
            LAYOUT_PROBES.set(None);
        }
    }
    assert!(
        LAYOUT_PROBES.get().is_none(),
        "nested layout limit measurement"
    );
    LAYOUT_PROBES.set(Some(0));
    let _reset = Reset;
    let result = build();
    (result, LAYOUT_PROBES.get().unwrap())
}

#[cfg(debug_assertions)]
pub(super) fn layout_probe() {
    if let Some(count) = LAYOUT_PROBES.get() {
        LAYOUT_PROBES.set(Some(count + 1));
    }
}
