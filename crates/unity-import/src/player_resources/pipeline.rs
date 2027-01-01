//! Decode-ahead pipeline for the resource plan: a worker pool decodes queued
//! assets ahead of the admitter, one admitter runs the serial admission and
//! discovery strictly in queue order, and encoders write sidecars from the
//! `(tree, resolutions)` the admitter hands them.
//!
//! Only script assets (the `MonoBehaviour` default arm) take the decode-ahead
//! path. Every other class runs on the admitter exactly as the serial planner
//! runs it, so admission, notes, differences and error ordering hold by
//! construction: the admitter is the only thread that touches the registry.

use std::{
    collections::VecDeque,
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex,
        mpsc::{self, Receiver, SyncSender},
    },
    thread::JoinHandle,
};

use super::PlayerError;
use crate::{
    player_meshes::DecodedMesh,
    player_scripts::{OwnedScriptData, ScriptFailure},
};
use worldrunner_unity_serialized::ClassId;
use worldrunner_unity_serialized::script_data::ScriptLayouts;

mod stats;
mod workers;

use stats::{DecodeStats, arrival_class, script_decoded_bytes};
pub(super) use workers::EncodeJob;
use workers::{
    DecodeMsg, EncodeDone, EncodeMsg, SharedMetadata, decoder_body, run_encoder, write_job,
};

/// How many decoded assets may sit ahead of the admitter.
const LOOKAHEAD: usize = 12;
/// The byte budget for decoded assets sitting ahead of the admitter:
/// the decoded-byte charges of submitted-but-unconsumed decodes.
/// Prefetch charges an estimate at submission and corrects it to the
/// actual decoded size when the result arrives; a prefetch that would
/// exceed it waits for the admitter to consume a result, so the pool
/// decodes in the order the walk needs instead of running far ahead and
/// holding decoded bytes without bound.
const DECODE_BYTE_BUDGET: u64 = 4 * 1024 * 1024;
/// The byte budget for the transients a decode holds while it runs,
/// summed over the decodes currently running on the pool. A decode's
/// source object bytes are read once and then copied into its result
/// (mesh vertex and index copies, texture pixel `Vec`s, script field
/// trees), so a decode's peak is its source plus its result, not its
/// result alone. A decode is charged its source estimate on top of its
/// decoded-byte charge; a prefetch that would push the transient total
/// past this budget waits, so several large decodes do not run at once
/// and the allocator does not have to hold their sources and results
/// together. This bounds the per-decode transient, which the decoded-byte
/// budget alone cannot see. The budget is per-decode, not per-window:
/// at 4 MiB a single 33.5 MiB texture array still runs alone (the
/// nothing-held exception), while a second large decode waits for it.
const TRANSIENT_BYTE_BUDGET: u64 = 4 * 1024 * 1024;
/// Heap bytes available to large script decodes before one must be consumed.
const LARGE_SCRIPT_BYTE_BUDGET: u64 = 512 * 1024 * 1024;
/// Conservative serialized-to-decoded heap multiplier used before script decode.
const LARGE_SCRIPT_HEAP_FACTOR: u64 = 28;
/// Worker threads decoding ahead of the admitter.
const DECODERS: usize = 8;
/// Encoder threads writing sidecars off the admitter.
const ENCODERS: usize = 4;
/// The payload-byte budget for encode jobs handed off but not yet
/// written. When the backlog is over it, the next `encode_bytes`
/// submission waits for one encoder to finish before handing off, so a
/// second large payload does not queue behind the first.
const ENCODE_BACKLOG_BUDGET: u64 = 4 * 1024 * 1024;

pub(super) struct Decoded {
    seq: usize,
    pub(super) result: Result<Result<OwnedScriptData, ScriptFailure>, PlayerError>,
    pub(super) mesh: Result<Result<DecodedMesh, String>, PlayerError>,
    pub(super) texture: Result<DecodedTexture, PlayerError>,
    pub(super) sprite: Result<crate::player_sprites::SpriteParts, PlayerError>,
}

impl Decoded {
    /// The actual decoded bytes held by this result: the payload `Vec`
    /// lengths of whichever decode ran. Error results hold nothing.
    /// Asset metadata (names, fields, plan structs) is small next to a
    /// pixel or mesh byte buffer, so the accounting charges the large
    /// buffers only, plus the owned strings a script decode holds.
    fn decoded_bytes(&self) -> u64 {
        if let Ok(Ok(mesh)) = &self.mesh {
            return mesh.bytes.len() as u64;
        }
        if let Ok(texture) = &self.texture
            && let Some(pixels) = &texture.pixels
        {
            return pixels.len() as u64;
        }
        if let Ok(Ok(data)) = &self.result {
            return script_decoded_bytes(data);
        }
        // An arrived sprite holds its decoded sprite and placement; charge
        // it the same flat amount as a script decode rather than zero, so
        // the live-byte accounting does not treat an arrived sprite as
        // holding nothing.
        if self.sprite.is_ok() {
            return Pipeline::sprite_decoded_bytes();
        }
        0
    }
}

/// A conservative decoded-byte estimate for a decode of `class` with
/// the given serialized object size, made before the decode runs.
/// Mesh and sprite decodes stay within a small multiple of the
/// serialized object, so the serialized size is their charge.
/// Texture pixel bytes are not computable from the object table
/// (the pixel range lives inside the object), so a texture is
/// charged its serialized size and corrected to the actual pixel
/// `Vec` when its result arrives. Script data is small next to a
/// texture or mesh, so a flat per-class estimate bounds the count,
/// not the bytes; the correction on arrival charges the real
/// value.
fn estimate_decoded_bytes(class: ClassId, serialized_size: u64) -> u64 {
    match class {
        ClassId::MONO_BEHAVIOUR => SCRIPT_DECODED_ESTIMATE,
        _ => serialized_size,
    }
}

/// Flat estimate charged for a script decode before it runs. Script
/// fields decode to small owned values; the actual charge is
/// corrected on arrival.
const SCRIPT_DECODED_ESTIMATE: u64 = 4096;

/// A texture decoded ahead of the admitter: its planned fields plus the
/// pixel bytes when they live in the object, or the streamed location
/// when they live in a `.resS` file.
pub(crate) struct DecodedTexture {
    pub(crate) class: ClassId,
    pub(crate) asset: DecodedTextureAsset,
    pub(crate) pixels: Option<Vec<u8>>,
}

pub(crate) enum DecodedTextureAsset {
    Texture2D(crate::player_sprites::Texture2DAsset),
    Layered(crate::player_resource_assets::LayeredTextureAsset),
}

pub(crate) struct Pipeline {
    decode_tx: SyncSender<DecodeMsg>,
    encode_tx: SyncSender<EncodeMsg>,
    decode_rx: Receiver<Decoded>,
    encode_done: Receiver<EncodeDone>,
    workers: Vec<JoinHandle<()>>,
    encoders: Vec<JoinHandle<()>>,
    io: Option<crate::plan_io::PlanIo>,
    next_submit: usize,
    prefetched: Vec<bool>,
    pending: VecDeque<Decoded>,
    pending_encodes: usize,
    /// Payload bytes of encode jobs handed off and not yet written.
    encode_backlog: u64,
    /// The lowest-seq encoder error seen by a backlog wait, for
    /// `drain_encodes` to surface: a completion consumed by the wait
    /// never reaches the drain, so its error is recorded here with the
    /// same lowest-seq rule the drain uses.
    first_encode_error: Option<(usize, PlayerError)>,
    /// Decoded-byte charge of each submitted-but-unconsumed decode, by
    /// sequence. `in_flight_total` is the sum of their charged sizes;
    /// the byte budget stops a prefetch from pushing it past
    /// `DECODE_BYTE_BUDGET`. `in_flight_count` is the number of submitted
    /// decodes not yet consumed: +1 at submit, -1 at release, exactly
    /// once per entry, whatever its estimate.
    in_flight: Vec<InFlightCharge>,
    in_flight_total: u64,
    in_flight_count: usize,
    /// The source-byte charge of each submitted-but-unconsumed decode,
    /// by sequence, for the transient budget: a decode's source object
    /// bytes live alongside its result while it runs. `transient_total`
    /// is the sum of the charges still held; a charge is released when
    /// the decode's result arrives, because the source is freed before
    /// the result is handed over. The transient budget stops a prefetch
    /// from pushing it past `TRANSIENT_BYTE_BUDGET`.
    transient: Vec<u64>,
    transient_total: u64,
    /// Estimated or actual heap held by admitted large scripts until consumption.
    large_script_total: u64,
    /// Arrival and consumption accounting for the measurement report.
    stats: DecodeStats,
}

/// The charge an in-flight decode holds against the decoded-byte budget,
/// keyed by sequence. `estimate` is the planner's guess made before the
/// decode ran; `decoded` is the actual decoded size, set when the result
/// arrives and used to correct the charge.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct InFlightCharge {
    estimate: u64,
    decoded: Option<u64>,
    /// Separate budget charge; large scripts do not consume the shared decode budget.
    large_script_charge: Option<u64>,
}

/// Whether an object belongs to the separately budgeted large-script class.
fn is_large_script(class: ClassId, size: u64) -> bool {
    class == ClassId::MONO_BEHAVIOUR && size > TRANSIENT_BYTE_BUDGET
}

/// Estimated decoded heap reserved before a large script starts decoding.
fn large_script_estimate(size: u64) -> u64 {
    size.saturating_mul(LARGE_SCRIPT_HEAP_FACTOR)
}

/// Allow overlap when estimates fit; an oversized first item cannot deadlock.
fn large_script_admitted(total: u64, estimate: u64, budget: u64) -> bool {
    total == 0 || total.saturating_add(estimate) <= budget
}

impl InFlightCharge {
    /// The bytes currently charged: the actual decoded size once known,
    /// the estimate before that.
    fn charged(&self) -> u64 {
        self.decoded.unwrap_or(self.estimate)
    }
}

/// Whether a prefetch may take `estimate` decoded bytes given the total
/// already charged. With nothing in flight the next item always goes
/// through, so a single decode larger than the whole budget cannot
/// deadlock the walk. A zero estimate never blocks: it holds nothing.
fn budget_allows(in_flight_total: u64, estimate: u64, budget: u64) -> bool {
    estimate == 0 || in_flight_total == 0 || in_flight_total.saturating_add(estimate) <= budget
}

/// The source-byte charge a decode holds against the transient budget.
/// The source object bytes are read into a `Vec` before the decode
/// builds its result, so a decode's peak is source plus result. The
/// charge is the serialized object size for the classes whose source is
/// the object, and zero for a sprite (its decode reads only the sprite
/// object and a placement lookup, both small next to the payloads the
/// budget guards). A decode with no charge never blocks the transient
/// budget, and with nothing charged the next decode always goes through,
/// so a single decode larger than the whole budget cannot deadlock.
fn transient_charge(class: ClassId, serialized_size: u64) -> u64 {
    match class {
        ClassId::SPRITE => 0,
        _ => serialized_size,
    }
}

/// Whether a prefetch may take `charge` source bytes given the transient
/// total already held, mirroring [`budget_allows`] for the transient
/// budget.
fn transient_allows(transient_total: u64, charge: u64, budget: u64) -> bool {
    charge == 0 || transient_total == 0 || transient_total.saturating_add(charge) <= budget
}

type ThreadBody = Box<dyn FnOnce() + Send>;

/// Start one thread per body, named `role-index`, adding each to `started`.
fn start_threads(
    role: &str,
    bodies: Vec<ThreadBody>,
    spawn: &mut impl FnMut(std::thread::Builder, ThreadBody) -> std::io::Result<JoinHandle<()>>,
    started: &mut Vec<JoinHandle<()>>,
) -> std::io::Result<()> {
    for (index, body) in bodies.into_iter().enumerate() {
        let name = format!("{role}-{index}");
        let builder = std::thread::Builder::new().name(name.clone());
        let handle = spawn(builder, body).map_err(|error| {
            std::io::Error::new(error.kind(), format!("cannot start thread {name}: {error}"))
        })?;
        started.push(handle);
    }
    Ok(())
}

fn decoder_bodies(
    data_dir: &Path,
    layouts: &ScriptLayouts,
    io: Option<&crate::plan_io::PlanIo>,
    rx: Receiver<DecodeMsg>,
    tx: &mpsc::Sender<Decoded>,
) -> Vec<ThreadBody> {
    // One shared metadata cache for every decoder: each worker opens its
    // own handle per path, but a file's header and object table are read
    // once and shared, instead of once per worker.
    let metadata = SharedMetadata::default();
    let rx = Arc::new(Mutex::new(rx));
    (0..DECODERS)
        .map(|_| {
            Box::new(decoder_body(
                data_dir.to_owned(),
                layouts.clone(),
                io.cloned(),
                metadata.clone(),
                rx.clone(),
                tx.clone(),
            )) as ThreadBody
        })
        .collect()
}

fn encoder_bodies(rx: Receiver<EncodeMsg>, done: &mpsc::Sender<EncodeDone>) -> Vec<ThreadBody> {
    let rx = Arc::new(Mutex::new(rx));
    (0..ENCODERS)
        .map(|_| {
            let (rx, done) = (rx.clone(), done.clone());
            Box::new(move || run_encoder(&rx, &done, write_job)) as ThreadBody
        })
        .collect()
}

impl Pipeline {
    pub(super) fn new(
        data_dir: &Path,
        layouts: &ScriptLayouts,
        io: Option<&crate::plan_io::PlanIo>,
    ) -> Result<Self, PlayerError> {
        Self::with_spawner(data_dir, layouts, io, std::thread::Builder::spawn)
    }

    /// Start every worker through `spawn`. If one cannot start, the ones
    /// already running are stopped and joined before the error is returned.
    fn with_spawner(
        data_dir: &Path,
        layouts: &ScriptLayouts,
        io: Option<&crate::plan_io::PlanIo>,
        mut spawn: impl FnMut(std::thread::Builder, ThreadBody) -> std::io::Result<JoinHandle<()>>,
    ) -> Result<Self, PlayerError> {
        let (decode_tx, decode_rx) = mpsc::sync_channel::<DecodeMsg>(LOOKAHEAD * 2);
        let (decoded_tx, decoded_rx) = mpsc::channel::<Decoded>();
        let (encode_tx, encode_rx) = mpsc::sync_channel::<EncodeMsg>(LOOKAHEAD);
        let (done_tx, done_rx) = mpsc::channel::<EncodeDone>();
        let decoder_bodies = decoder_bodies(data_dir, layouts, io, decode_rx, &decoded_tx);
        drop(decoded_tx);
        let encoder_bodies = encoder_bodies(encode_rx, &done_tx);
        drop(done_tx);
        let mut workers = Vec::new();
        let mut encoders = Vec::new();
        let started = start_threads("decode", decoder_bodies, &mut spawn, &mut workers)
            .and_then(|()| start_threads("encode", encoder_bodies, &mut spawn, &mut encoders));
        if let Err(source) = started {
            // Closing the channels ends the threads that did start.
            drop((decode_tx, encode_tx));
            for handle in workers.into_iter().chain(encoders) {
                let _ = handle.join();
            }
            return Err(PlayerError::Io {
                path: data_dir.to_owned(),
                source,
            });
        }
        Ok(Self {
            decode_tx,
            encode_tx,
            decode_rx: decoded_rx,
            encode_done: done_rx,
            workers,
            encoders,
            io: io.cloned(),
            next_submit: 0,
            prefetched: Vec::new(),
            pending: VecDeque::new(),
            pending_encodes: 0,
            encode_backlog: 0,
            first_encode_error: None,
            in_flight: Vec::new(),
            in_flight_total: 0,
            in_flight_count: 0,
            transient: Vec::new(),
            transient_total: 0,
            large_script_total: 0,
            stats: DecodeStats::default(),
        })
    }

    /// Decode every script asset and mesh in `registry`'s queue starting at
    /// `from`, ahead of the admitter, up to the look-ahead window. Other
    /// classes plan on the admitter as serial does. A primitive mesh is
    /// skipped: its generated decode is not read from a file. Every other
    /// admitted mesh is decoded by the pool: admission only probed that it
    /// decodes.
    ///
    /// The window is bounded both ways: at most `LOOKAHEAD` queue positions
    /// ahead of `from`, and the decoded-byte charges of submitted-but-
    /// unconsumed decodes stay under `DECODE_BYTE_BUDGET`. When the byte
    /// budget is full, the prefetch stops and the walk admits the next
    /// position instead, which consumes a result and frees the window;
    /// the pool then decodes in admitter order rather than running far
    /// ahead.
    pub(super) fn prefetch(&mut self, registry: &mut super::Registry, from: usize) {
        // Skip over non-decodable entries: they plan on the admitter, but
        // the window is measured in queue positions, so a run of them must
        // not starve the decoders of later script assets and meshes.
        while self.next_submit < registry.queue.len() && self.next_submit - from < LOOKAHEAD {
            let seq = self.next_submit;
            if self.prefetched.len() <= seq {
                self.prefetched.resize(seq + 1, false);
            }
            let key = registry.queue[seq].0.clone();
            let class = registry.queue[seq].1;
            let msg = match class {
                ClassId::MONO_BEHAVIOUR => Some(DecodeMsg::Work(seq, key.clone())),
                ClassId::MESH
                    if !registry.rejected.contains(&key) && !registry.is_primitive_mesh(&key) =>
                {
                    Some(DecodeMsg::Mesh(seq, key.clone()))
                }
                ClassId::TEXTURE_2D
                | ClassId::TEXTURE_2D_ARRAY
                | ClassId::CUBEMAP
                | ClassId::TEXTURE_3D => Some(DecodeMsg::Texture(seq, key.clone(), class)),
                ClassId::SPRITE => Some(DecodeMsg::Sprite(seq, key.clone())),
                _ => None,
            };
            let Some(msg) = msg else {
                self.next_submit += 1;
                continue;
            };
            // Charge an estimate of the decoded bytes before submitting: a
            // per-class flat estimate for scripts, the serialized size for
            // meshes and sprites. Texture pixels are not computable from
            // the object table, so a texture is charged its serialized size
            // here and corrected to the actual pixel bytes when its result
            // arrives. A zero estimate holds nothing and never blocks.
            let serialized_size = registry.files.object_size(&key.0, key.1);
            let estimate = estimate_decoded_bytes(class, serialized_size);
            let charge = transient_charge(class, serialized_size);
            let large = is_large_script(class, serialized_size);
            let allowed = if large {
                large_script_admitted(
                    self.large_script_total,
                    large_script_estimate(serialized_size),
                    LARGE_SCRIPT_BYTE_BUDGET,
                )
            } else {
                budget_allows(self.in_flight_total, estimate, DECODE_BYTE_BUDGET)
                    && transient_allows(self.transient_total, charge, TRANSIENT_BYTE_BUDGET)
            };
            if !allowed {
                // A budget is full. Leave `next_submit` on this entry so
                // the walk consumes one result first, then this prefetch
                // resumes and submits it. A single decode larger than the
                // whole budget still goes through: with nothing in flight,
                // waiting would deadlock.
                break;
            }
            self.next_submit += 1;
            self.prefetched[seq] = true;
            self.submit_in_flight(
                seq,
                if large { 0 } else { estimate },
                class,
                serialized_size,
            );
            if self.transient.len() <= seq {
                self.transient.resize(seq + 1, 0);
            }
            self.transient[seq] = if large { 0 } else { charge };
            if !large {
                self.transient_total = self.transient_total.saturating_add(charge);
            }
            let _ = self.decode_tx.send(msg);
        }
    }

    /// Whether `seq` was submitted to the decode pool. The walk takes a
    /// prefetched mesh from the pool; a mesh admitted before the walk
    /// was never submitted and plans as serial does.
    pub(super) fn prefetched(&self, seq: usize) -> bool {
        self.prefetched.get(seq).copied().unwrap_or(false)
    }

    /// The decoded result for queue position `seq`, waiting only until it is
    /// ready. Results that arrive for later positions are buffered. Time spent
    /// in `recv` here is blocked waiting, recorded against `class` so the
    /// admitter's own work and its wait stay separate; the buffered hit
    /// above is not wait.
    pub(super) fn take(&mut self, seq: usize, class: ClassId) -> Option<Decoded> {
        if let Some(pos) = self.pending.iter().position(|d| d.seq == seq) {
            let decoded = self.pending.remove(pos)?;
            self.release_in_flight(&decoded);
            return Some(decoded);
        }
        loop {
            let started = std::time::Instant::now();
            let received = self.decode_rx.recv();
            if let Some(io) = &self.io {
                io.class_wait(&class.to_string(), started.elapsed());
            }
            match received {
                Ok(d) if d.seq == seq => {
                    // A direct hit never entered `pending`, so it was never
                    // corrected or recorded: do both now, then release.
                    let actual = d.decoded_bytes();
                    self.correct_in_flight(d.seq, actual);
                    self.release_transient(d.seq);
                    let in_flight = self.in_flight_count;
                    self.stats
                        .note_arrival(arrival_class(&d), actual, in_flight);
                    self.release_in_flight(&d);
                    return Some(d);
                }
                Ok(d) => {
                    self.note_arrival(&d);
                    self.pending.push_back(d);
                }
                Err(_) => {
                    self.release_unfinished();
                    return None;
                }
            }
        }
    }

    /// Record an arrival buffered into `pending`: correct the charge to
    /// the actual decoded size, release the transient charge (the source
    /// bytes are freed before the result is handed over), and record the
    /// live-bytes peak.
    fn note_arrival(&mut self, decoded: &Decoded) {
        let actual = decoded.decoded_bytes();
        self.correct_in_flight(decoded.seq, actual);
        self.release_transient(decoded.seq);
        let in_flight = self.in_flight_count;
        self.stats
            .note_arrival(arrival_class(decoded), actual, in_flight);
    }

    /// Release `seq`'s transient charge when its result arrives: the
    /// decode's source bytes are freed before the result is handed over,
    /// so later prefetches may run ahead again.
    fn release_transient(&mut self, seq: usize) {
        if let Some(charge) = self.transient.get_mut(seq) {
            let held = std::mem::take(charge);
            self.transient_total = self.transient_total.saturating_sub(held);
        }
    }

    /// Clear charges left behind when decoder senders stop before results arrive.
    fn release_unfinished(&mut self) {
        self.in_flight_total = 0;
        self.in_flight_count = 0;
        self.large_script_total = 0;
        self.transient_total = 0;
        self.in_flight.fill(InFlightCharge::default());
        self.transient.fill(0);
    }

    /// Correct `seq`'s charge from its estimate to the actual decoded
    /// size, adjusting the total by the difference.
    fn correct_in_flight(&mut self, seq: usize, actual: u64) {
        if let Some(charge) = self.in_flight.get_mut(seq) {
            let previous = charge.charged();
            charge.decoded = Some(actual);
            if let Some(held) = charge.large_script_charge {
                self.large_script_total = self
                    .large_script_total
                    .saturating_sub(held)
                    .saturating_add(actual);
                charge.large_script_charge = Some(actual);
            } else {
                self.in_flight_total = self
                    .in_flight_total
                    .saturating_sub(previous)
                    .saturating_add(actual);
            }
        }
    }

    /// The measurement report for the harness: peak live decoded bytes
    /// by class, the overall peak, and the peak in-flight count.
    pub(super) fn decode_stats(&self) -> (u64, std::collections::BTreeMap<String, u64>, usize) {
        (
            self.stats.peak_live,
            self.stats
                .report_by_class()
                .into_iter()
                .map(|(name, peak)| (name.to_owned(), peak))
                .collect(),
            self.stats.peak_in_flight,
        )
    }

    /// The flat decoded-byte charge of an arrived sprite: the same flat
    /// amount as a script decode, rather than zero.
    pub(super) fn sprite_decoded_bytes() -> u64 {
        SCRIPT_DECODED_ESTIMATE
    }

    /// Record a submitted decode against the in-flight counter: +1 at
    /// submit, before the decode runs, whatever its estimate. A decode
    /// submitted with a zero estimate still counts as in flight until
    /// consumed.
    fn submit_in_flight(
        &mut self,
        seq: usize,
        estimate: u64,
        class: ClassId,
        serialized_size: u64,
    ) {
        if self.in_flight.len() <= seq {
            self.in_flight.resize(seq + 1, InFlightCharge::default());
        }
        self.in_flight[seq].estimate = estimate;
        self.in_flight_total = self.in_flight_total.saturating_add(estimate);
        self.in_flight_count += 1;
        if is_large_script(class, serialized_size) {
            let charge = large_script_estimate(serialized_size);
            self.in_flight[seq].large_script_charge = Some(charge);
            self.large_script_total = self.large_script_total.saturating_add(charge);
        }
    }

    /// Charge the byte budget back when the admitter consumes `decoded`:
    /// the decoded value leaves the window, so later prefetches may run
    /// ahead again. Releases exactly once per submitted entry, using the
    /// actual decoded size the charge was corrected to on arrival.
    fn release_in_flight(&mut self, decoded: &Decoded) {
        let Some(charge) = self.in_flight.get_mut(decoded.seq) else {
            return;
        };
        let actual = charge.decoded.unwrap_or_else(|| decoded.decoded_bytes());
        let large_charge = charge.large_script_charge;
        if large_charge.is_none() {
            self.in_flight_total = self.in_flight_total.saturating_sub(actual);
        }
        *charge = InFlightCharge::default();
        self.in_flight_count = self.in_flight_count.saturating_sub(1);
        if let Some(held) = large_charge {
            self.large_script_total = self.large_script_total.saturating_sub(held);
        }
        self.stats.note_consumed(arrival_class(decoded), actual);
    }

    /// Account for a handed-off encode job: the payload waits in the
    /// channel and on the encoder, not on the admitter.
    fn note_encode(&mut self, bytes: u64) {
        self.encode_backlog = self.encode_backlog.saturating_add(bytes);
    }

    /// Account for an encoder's completion: its payload has been written
    /// and the bytes leave the backlog.
    fn note_encode_done(&mut self, bytes: u64) {
        self.encode_backlog = self.encode_backlog.saturating_sub(bytes);
    }

    /// Hand a finished `(tree, resolutions)` to an encoder thread.
    pub(super) fn encode(&mut self, seq: usize, path: PathBuf, job: EncodeJob) {
        let io = self.io.clone();
        let _ = self.encode_tx.send(EncodeMsg::Write { seq, path, io, job });
        self.pending_encodes += 1;
    }

    /// Hand raw resource bytes to an encoder thread: the write is a plain
    /// file write, with no encoding step. Submission waits when the backlog
    /// of handed-off but unwritten payload bytes is over
    /// [`ENCODE_BACKLOG_BUDGET`], so the admitter does not queue a second
    /// 33.5 MiB payload behind one already waiting on an encoder.
    pub(super) fn encode_bytes(&mut self, seq: usize, path: PathBuf, bytes: Vec<u8>) {
        if self.encode_backlog > ENCODE_BACKLOG_BUDGET {
            self.wait_for_encode_done();
        }
        let io = self.io.clone();
        self.note_encode(bytes.len() as u64);
        let _ = self.encode_tx.send(EncodeMsg::Write {
            seq,
            path,
            io,
            job: EncodeJob::Bytes(bytes),
        });
        self.pending_encodes += 1;
    }

    /// Wait until the encode backlog is under budget, receiving
    /// completions as they arrive. A completion may free nothing (a
    /// field-tree write reports 0 bytes), so the wait loops until the
    /// backlog falls or no encodes remain. Every completion's error is
    /// kept for `drain_encodes`, with the lowest seq winning. If the
    /// encoder thread ends, the recorded error is the one
    /// `drain_encodes` reports and the wait stops.
    fn wait_for_encode_done(&mut self) {
        while self.encode_backlog > ENCODE_BACKLOG_BUDGET && self.pending_encodes > 0 {
            if let Ok(done) = self.encode_done.recv() {
                self.pending_encodes = self.pending_encodes.saturating_sub(1);
                self.note_encode_done(done.bytes);
                self.record_encode_error(done.seq, done.result);
            } else {
                self.record_encode_error(
                    usize::MAX,
                    Err(PlayerError::Io {
                        path: PathBuf::new(),
                        source: std::io::Error::other("encoder thread ended"),
                    }),
                );
                break;
            }
        }
    }

    /// Keep an encode completion's error when its seq is lower than any
    /// error kept so far, matching `drain_encodes`' lowest-seq rule.
    fn record_encode_error(&mut self, seq: usize, result: Result<(), PlayerError>) {
        if let Err(error) = result
            && self
                .first_encode_error
                .as_ref()
                .is_none_or(|(kept, _)| seq < *kept)
        {
            self.first_encode_error = Some((seq, error));
        }
    }

    /// Wait for every handed-off sidecar and return the error of the lowest
    /// queue position, matching the serial walk's first failure. Encoders
    /// write distinct final names, so only which error surfaces is ordered;
    /// `sidecar::publish` leaves no partial file behind on error. Errors
    /// already kept by a backlog wait compete with the drained ones by
    /// the same lowest-seq rule.
    pub(super) fn drain_encodes(&mut self) -> Result<(), PlayerError> {
        let mut first = self.first_encode_error.take();
        while self.pending_encodes > 0 {
            self.pending_encodes -= 1;
            let done = self.encode_done.recv().map_err(|_| PlayerError::Io {
                path: PathBuf::new(),
                source: std::io::Error::other("encoder thread ended"),
            })?;
            self.note_encode_done(done.bytes);
            if let Err(error) = done.result
                && first.as_ref().is_none_or(|(seq, _)| done.seq < *seq)
            {
                first = Some((done.seq, error));
            }
        }
        match first {
            Some((_, error)) => Err(error),
            None => Ok(()),
        }
    }

    /// Close the pools and join every thread.
    pub(super) fn close(mut self) {
        self.shutdown();
    }

    /// Send Done to every worker and encoder and join them, so no thread
    /// outlives the call even when an early `?` skips `close`.
    fn shutdown(&mut self) {
        for _ in 0..DECODERS {
            let _ = self.decode_tx.send(DecodeMsg::Done);
        }
        for _ in 0..ENCODERS {
            let _ = self.encode_tx.send(EncodeMsg::Done);
        }
        for handle in self.workers.drain(..) {
            let _ = handle.join();
        }
        for handle in self.encoders.drain(..) {
            let _ = handle.join();
        }
    }
}

impl Drop for Pipeline {
    fn drop(&mut self) {
        // Encode jobs still in flight finish before their threads stop, so a
        // sidecar never publishes after the plan has returned.
        while self.pending_encodes > 0 {
            self.pending_encodes -= 1;
            if let Ok(done) = self.encode_done.recv() {
                self.note_encode_done(done.bytes);
            }
        }
        self.shutdown();
    }
}

#[cfg(test)]
mod tests;
#[cfg(test)]
mod worker_tests;
