use std::cell::Cell;

thread_local! {
    static COUNTS: Cell<[usize; 2]> = const { Cell::new([0; 2]) };
}

pub(crate) fn take() -> [usize; 2] {
    COUNTS.take()
}

pub(super) fn encoded(tag: [u8; 4]) {
    count(tag, 0);
}

pub(super) fn decoded(tag: [u8; 4]) {
    count(tag, 1);
}

fn count(tag: [u8; 4], direction: usize) {
    if matches!(&tag, b"MATL" | b"REND") {
        let mut counts = COUNTS.get();
        counts[direction] += 1;
        COUNTS.set(counts);
    }
}
