use std::cell::Cell;

thread_local! {
    pub(crate) static DRAW_FILTERS: Cell<usize> = const { Cell::new(0) };
    pub(crate) static PAIR_FILTERS: Cell<usize> = const { Cell::new(0) };
    pub(crate) static SHADOW_READ_LISTS: Cell<usize> = const { Cell::new(0) };
    pub(crate) static BLEND_VARIANT_REQUESTS: Cell<usize> = const { Cell::new(0) };
    pub(crate) static PASS_SCANS: Cell<usize> = const { Cell::new(0) };
}
