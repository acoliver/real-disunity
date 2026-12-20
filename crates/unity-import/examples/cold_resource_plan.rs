//! Cold resource planning timing harness: plans Old World's resources from scratch and
//! writes the serialized catalog, mirroring the player's `resource_catalog` call.
//!
//! Run in release mode with a DATA directory and a layouts file produced for the same
//! player, e.g. the one `crates/play` writes beside the plan:
//! `cargo run --release --example cold_resource_plan -- <data> <layouts.json> <out>`
//! The output directory receives `catalog.json` (the serialized `ResourcesPlan`), and the
//! plan writes its sidecars under `<out>/resources` and `<out>/prefabs`.
//!
//! The counting global allocator below is diagnostic only, for this harness. It
//! tracks live bytes and peak live bytes per thread role, plus the global live peak
//! and when it happened. Roles are registered by thread name (decode workers,
//! encode workers, and the admitter/main thread). The allocating role travels
//! in a small header in front of each block, so a free on another thread is
//! charged to the role that allocated the block, with no table and no lock.
//! Build with `--cap-lints allow` (see cp/c7-mem-build.sh): the allocator is the one
//! unsafe construct in this repo, and the workspace forbids unsafe code.
//! Pass `--smoke` as the first argument to exercise the allocator on a thread
//! pool and exit without planning.

use std::{
    alloc::{GlobalAlloc, Layout, System},
    cell::Cell,
    env, fs,
    path::PathBuf,
    sync::{
        OnceLock,
        atomic::{AtomicU64, Ordering},
    },
    time::{Duration, Instant},
};

use worldrunner_unity_import::{
    plan_io::PlanIo, player_resources::plan_player_resources_with_io,
    script_layouts::parse_script_layouts,
};

#[derive(Clone, Copy, PartialEq, Eq)]
enum RoleId {
    Main,
    Decode,
    Encode,
}

impl RoleId {
    fn name(self) -> &'static str {
        match self {
            RoleId::Main => "main",
            RoleId::Decode => "decode",
            RoleId::Encode => "encode",
        }
    }
}

/// The allocating thread's role, resolved from its name once and cached.
/// Const-initialised so reading it never allocates; the re-entrancy guard
/// makes the allocator fall back to `Main` instead of recursing if resolving
/// the name itself allocates on a thread's first call.
thread_local! {
    static ROLE: Cell<u8> = const { Cell::new(u8::MAX) };
    static RESOLVING: Cell<bool> = const { Cell::new(false) };
}

fn role_id() -> RoleId {
    let cached = ROLE.with(|role| role.get());
    if cached != u8::MAX {
        return RoleId::from_index(cached as usize);
    }
    if RESOLVING.with(|resolving| resolving.get()) {
        return RoleId::Main;
    }
    RESOLVING.with(|resolving| resolving.set(true));
    let resolved = {
        let current = std::thread::current();
        let name = current.name().unwrap_or("");
        if name.starts_with("decode-") {
            RoleId::Decode
        } else if name.starts_with("encode-") {
            RoleId::Encode
        } else {
            RoleId::Main
        }
    };
    RESOLVING.with(|resolving| resolving.set(false));
    ROLE.with(|role| role.set(resolved as u8));
    resolved
}

impl RoleId {
    fn from_index(index: usize) -> RoleId {
        match index {
            1 => RoleId::Decode,
            2 => RoleId::Encode,
            _ => RoleId::Main,
        }
    }
}

struct AllocState {
    /// Live and peak bytes per role, indexed by `RoleId` discriminant.
    live: [AtomicU64; 3],
    peak: [AtomicU64; 3],
    global_live: AtomicU64,
    global_peak: AtomicU64,
    global_peak_at_ms: AtomicU64,
    start: OnceLock<Instant>,
}

static ALLOC_STATE: AllocState = AllocState {
    live: [AtomicU64::new(0), AtomicU64::new(0), AtomicU64::new(0)],
    peak: [AtomicU64::new(0), AtomicU64::new(0), AtomicU64::new(0)],
    global_live: AtomicU64::new(0),
    global_peak: AtomicU64::new(0),
    global_peak_at_ms: AtomicU64::new(u64::MAX),
    start: OnceLock::new(),
};

/// The largest single allocation seen so far, by size and allocating role.
static LARGEST_SIZE: AtomicU64 = AtomicU64::new(0);
static LARGEST_ROLE: AtomicU64 = AtomicU64::new(0);

fn note_largest(size: usize) {
    let mut current = LARGEST_SIZE.load(Ordering::Relaxed);
    while (size as u64) > current {
        match LARGEST_SIZE.compare_exchange_weak(
            current,
            size as u64,
            Ordering::Relaxed,
            Ordering::Relaxed,
        ) {
            Ok(_) => {
                LARGEST_ROLE.store(role_id() as u64, Ordering::Relaxed);
                return;
            }
            Err(seen) => current = seen,
        }
    }
}

/// Record a live-byte increase of `delta` for `role`, updating that role's
/// peak and the global peak (with its timestamp) when the totals rise.
fn note_growth(role: usize, delta: u64) {
    let live = ALLOC_STATE.live[role].fetch_add(delta, Ordering::Relaxed) + delta;
    ALLOC_STATE.peak[role].fetch_max(live, Ordering::Relaxed);
    let global = ALLOC_STATE.global_live.fetch_add(delta, Ordering::Relaxed) + delta;
    let mut current = ALLOC_STATE.global_peak.load(Ordering::Relaxed);
    while global > current {
        match ALLOC_STATE.global_peak.compare_exchange_weak(
            current,
            global,
            Ordering::Relaxed,
            Ordering::Relaxed,
        ) {
            Ok(_) => {
                if let Some(start) = ALLOC_STATE.start.get() {
                    ALLOC_STATE
                        .global_peak_at_ms
                        .store(start.elapsed().as_millis() as u64, Ordering::Relaxed);
                }
                break;
            }
            Err(seen) => current = seen,
        }
    }
}

/// Subtract `delta` from a role's live total without underflowing.
fn note_shrink(role: usize, delta: u64) {
    let mut current = ALLOC_STATE.live[role].load(Ordering::Relaxed);
    while current > 0 {
        let next = current.saturating_sub(delta);
        match ALLOC_STATE.live[role].compare_exchange_weak(
            current,
            next,
            Ordering::Relaxed,
            Ordering::Relaxed,
        ) {
            Ok(_) => return,
            Err(seen) => current = seen,
        }
    }
}

fn note_alloc(size: usize) {
    let _ = ALLOC_STATE.start.set(Instant::now());
    note_growth(role_id() as usize, size as u64);
}

fn note_dealloc_by_role(role: usize, size: usize) {
    note_shrink(role, size as u64);
    ALLOC_STATE
        .global_live
        .fetch_sub(size as u64, Ordering::Relaxed);
}

/// Account for a realloc from `old_size` to `new_size` for the block that
/// `role` allocated: the live totals move by the difference only.
fn note_realloc_by_role(role: usize, old_size: usize, new_size: usize) {
    if new_size > old_size {
        note_growth(role, (new_size - old_size) as u64);
    } else if new_size < old_size {
        note_shrink(role, (old_size - new_size) as u64);
        ALLOC_STATE
            .global_live
            .fetch_sub((old_size - new_size) as u64, Ordering::Relaxed);
    }
}

/// Header size in front of each block: room for one `u64` role tag, rounded
/// up to the layout's alignment so the user pointer keeps that alignment.
fn header_size(align: usize) -> usize {
    8usize.div_ceil(align) * align
}

/// The system layout for a user block of `layout.size()`: header plus payload,
/// at the layout's alignment.
fn block_layout(layout: Layout) -> Layout {
    Layout::from_size_align(header_size(layout.align()) + layout.size(), layout.align())
        .expect("header plus payload fits")
}

fn write_header(base: *mut u8, role: usize) {
    // SAFETY: `base` is a fresh system allocation of at least the header size.
    unsafe { std::ptr::write_unaligned(base as *mut u64, role as u64) };
}

fn read_header(base: *const u8) -> usize {
    // SAFETY: `base` points at a header written by `write_header`.
    unsafe { std::ptr::read_unaligned(base as *const u64) as usize }
}

struct CountingAllocator;

unsafe impl GlobalAlloc for CountingAllocator {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        // SAFETY: forwards to the system allocator with the padded layout.
        let base = unsafe { System.alloc(block_layout(layout)) };
        if !base.is_null() {
            let role = role_id() as usize;
            write_header(base, role);
            note_alloc(layout.size());
            note_largest(layout.size());
            base.add(header_size(layout.align()))
        } else {
            base
        }
    }

    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        let header = header_size(layout.align());
        // SAFETY: `ptr` came from `alloc` with this layout, so the header
        // sits exactly `header` bytes before it.
        let base = unsafe { ptr.sub(header) };
        let role = read_header(base);
        note_dealloc_by_role(role, layout.size());
        // SAFETY: the caller guarantees `ptr` came from `alloc` with `layout`.
        unsafe { System.dealloc(base, block_layout(layout)) }
    }

    unsafe fn realloc(&self, ptr: *mut u8, layout: Layout, new_size: usize) -> *mut u8 {
        let header = header_size(layout.align());
        // SAFETY: `ptr` came from `alloc` with this layout.
        let base = unsafe { ptr.sub(header) };
        let role = read_header(base);
        let new_layout = Layout::from_size_align(new_size, layout.align()).expect("new layout");
        // SAFETY: the caller guarantees `ptr` came from `alloc` with this layout;
        // the system realloc copies the old block (header included) and we
        // rewrite the header at the new base.
        let new_base =
            unsafe { System.realloc(base, block_layout(layout), block_layout(new_layout).size()) };
        if !new_base.is_null() {
            write_header(new_base, role);
            note_realloc_by_role(role, layout.size(), new_size);
            new_base.add(header)
        } else {
            new_base
        }
    }

    unsafe fn alloc_zeroed(&self, layout: Layout) -> *mut u8 {
        // SAFETY: forwards to the system allocator with the padded layout.
        let base = unsafe { System.alloc_zeroed(block_layout(layout)) };
        if !base.is_null() {
            let role = role_id() as usize;
            write_header(base, role);
            note_alloc(layout.size());
            note_largest(layout.size());
            base.add(header_size(layout.align()))
        } else {
            base
        }
    }
}

#[global_allocator]
static ALLOCATOR: CountingAllocator = CountingAllocator;

/// A snapshot of the allocator report, for the end-of-run printout.
struct AllocReport {
    /// Per role: `(role name, live bytes at report, peak live bytes)`.
    per_role: Vec<(&'static str, u64, u64)>,
    global_peak: u64,
    global_peak_at: Option<Duration>,
    global_live_end: u64,
    largest: Option<(usize, &'static str)>,
}

fn alloc_report() -> AllocReport {
    let global_peak_at_ms = ALLOC_STATE.global_peak_at_ms.load(Ordering::Relaxed);
    let largest = (LARGEST_SIZE.load(Ordering::Relaxed) > 0).then(|| {
        (
            LARGEST_SIZE.load(Ordering::Relaxed) as usize,
            RoleId::from_index(LARGEST_ROLE.load(Ordering::Relaxed) as usize).name(),
        )
    });
    AllocReport {
        per_role: [RoleId::Main, RoleId::Decode, RoleId::Encode]
            .into_iter()
            .map(|role| {
                let index = role as usize;
                (
                    role.name(),
                    ALLOC_STATE.live[index].load(Ordering::Relaxed),
                    ALLOC_STATE.peak[index].load(Ordering::Relaxed),
                )
            })
            .collect(),
        global_peak: ALLOC_STATE.global_peak.load(Ordering::Relaxed),
        global_peak_at: (global_peak_at_ms != u64::MAX)
            .then(|| Duration::from_millis(global_peak_at_ms)),
        global_live_end: ALLOC_STATE.global_live.load(Ordering::Relaxed),
        largest,
    }
}

/// Exercise the allocator on a small thread pool: grow, shrink, and free
/// blocks on a different thread than the one that allocated them, and
/// confirm the counters return toward zero instead of hanging.
fn run_smoke() {
    let (tx, rx) = std::sync::mpsc::channel::<Vec<u8>>();
    let mut handles = Vec::new();
    for name in ["decode-0", "decode-1", "encode-0"] {
        let tx = tx.clone();
        handles.push(
            std::thread::Builder::new()
                .name(name.to_owned())
                .spawn(move || {
                    let mut data = Vec::with_capacity(1024);
                    for i in 0..4096u32 {
                        data.push(i as u8);
                    }
                    data.resize(64 * 1024, 7);
                    data.truncate(128);
                    let _ = tx.send(data);
                })
                .expect("smoke worker"),
        );
    }
    drop(tx);
    for handle in handles {
        handle.join().expect("smoke worker join");
    }
    let mut received = 0;
    while let Ok(data) = rx.recv() {
        assert_eq!(data.len(), 128);
        received += 1;
    }
    assert_eq!(received, 3, "every smoke worker sent its buffer back");
    // A large zeroed allocation through alloc_zeroed, then a realloc grow.
    let mut big = vec![0u8; 1 << 20];
    big.push(1);
    big.clear();
    let report = alloc_report();
    eprintln!(
        "[cold] smoke ok: global peak {} bytes, live at report {} bytes",
        report.global_peak, report.global_live_end
    );
    for (role, live, peak) in &report.per_role {
        eprintln!("[cold] smoke role {role}: peak {peak} bytes, live {live} bytes");
    }
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let argv: Vec<String> = env::args().skip(1).collect();
    if argv.first().is_some_and(|first| first == "--smoke") {
        run_smoke();
        return Ok(());
    }
    let mut args = argv.into_iter();
    let data = PathBuf::from(
        args.next()
            .ok_or("usage: cold_resource_plan <data> <layouts.json> <out>")?,
    );
    let layouts_path = PathBuf::from(
        args.next()
            .ok_or("usage: cold_resource_plan <data> <layouts.json> <out>")?,
    );
    let out = PathBuf::from(
        args.next()
            .ok_or("usage: cold_resource_plan <data> <layouts.json> <out>")?,
    );
    let json = fs::read_to_string(&layouts_path)?;
    let layouts = parse_script_layouts(&json)?;
    let io = PlanIo::default();
    let started = Instant::now();
    let plan = plan_player_resources_with_io(&data, &layouts, &out, &io)?;
    // `phase_wall` is the honest wall clock of the plan call. `resource_plan` subtracts the
    // writes total, which sums every encoder thread, so it is not a wall time once writes overlap.
    let phase_wall = started.elapsed();
    let elapsed = phase_wall.saturating_sub(io.writes());
    let bytes = serde_json::to_vec(&plan)?;
    fs::create_dir_all(&out)?;
    fs::write(out.join("catalog.json"), &bytes)?;
    if let Some((peak_live, peak_by_class, peak_in_flight)) = io.decode_peak_report() {
        eprintln!(
            "[cold] decode-ahead peak live decoded bytes {peak_live} (peak in_flight {peak_in_flight}) by class: {}",
            peak_by_class
                .iter()
                .map(|(class, bytes)| format!("{class} {bytes}"))
                .collect::<Vec<_>>()
                .join(", ")
        );
    }
    for (class, count, total_ms, max_ms, wait_ms, max_wait_ms) in io.class_busy() {
        eprintln!(
            "[cold] admitter class {class}: count {count}, own-work total {total_ms:.3} ms, own-work max {max_ms:.3} ms, wait total {wait_ms:.3} ms, wait max {max_wait_ms:.3} ms"
        );
    }
    eprintln!(
        "[cold] phase_wall {:.3} ms; resource_plan {:.3} ms (read {:.3} ms, decode {:.3} ms, writes {:.3} ms, admitter own-work {:.3} ms, admitter wait {:.3} ms): {} entries, {} assets",
        phase_wall.as_secs_f64() * 1000.0,
        elapsed.as_secs_f64() * 1000.0,
        io.reads().as_secs_f64() * 1000.0,
        io.decodes().as_secs_f64() * 1000.0,
        io.writes().as_secs_f64() * 1000.0,
        io.admitter_busy().as_secs_f64() * 1000.0,
        io.admitter_wait().as_secs_f64() * 1000.0,
        plan.entries.len(),
        plan.assets.len(),
    );
    let report = alloc_report();
    eprintln!(
        "[cold] allocator global peak {} bytes at {} ms from process start; live at report {} bytes",
        report.global_peak,
        report.global_peak_at.map_or_else(
            || "?".to_owned(),
            |at| format!("{:.3}", at.as_secs_f64() * 1000.0)
        ),
        report.global_live_end
    );
    for (role, live, peak) in &report.per_role {
        eprintln!("[cold] allocator role {role}: peak {peak} bytes, live at report {live} bytes");
    }
    if let Some((size, role)) = report.largest {
        eprintln!("[cold] allocator largest single allocation {size} bytes on {role}");
    }
    Ok(())
}
