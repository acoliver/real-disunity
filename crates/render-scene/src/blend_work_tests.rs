use std::cell::Cell;

thread_local! {
    pub(crate) static DRAW_FILTERS: Cell<usize> = const { Cell::new(0) };
    pub(crate) static PAIR_FILTERS: Cell<usize> = const { Cell::new(0) };
    pub(crate) static SHADOW_READ_LISTS: Cell<usize> = const { Cell::new(0) };
    pub(crate) static BLEND_VARIANT_REQUESTS: Cell<usize> = const { Cell::new(0) };
    pub(crate) static PASS_SCANS: Cell<usize> = const { Cell::new(0) };
}

pub(crate) fn take() -> [usize; 4] {
    [
        &DRAW_FILTERS,
        &PAIR_FILTERS,
        &SHADOW_READ_LISTS,
        &PASS_SCANS,
    ]
    .map(|counter| counter.with(|n| n.replace(0)))
}
