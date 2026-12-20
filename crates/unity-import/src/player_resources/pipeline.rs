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
};

use super::{ObjectKey, PlayerError, sidecar};
use crate::{
    player_files::WorkerFiles,
    player_meshes::{DecodedMesh, decode_mesh_owned},
    player_scripts::{OwnedScriptData, ScriptFailure, decode_script_asset_owned},
    player_values::{stream, stream_references::Branches},
};
use worldrunner_unity_serialized::script_data::ScriptLayouts;
use worldrunner_unity_serialized::{ClassId, SerializedFile};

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
/// Worker threads decoding ahead of the admitter.
const DECODERS: usize = 8;
/// Encoder threads writing sidecars off the admitter.
const ENCODERS: usize = 4;
/// The payload-byte budget for encode jobs handed off but not yet
/// written. When the backlog is over it, the next `encode_bytes`
/// submission waits for one encoder to finish before handing off, so a
/// second large payload does not queue behind the first.
const ENCODE_BACKLOG_BUDGET: u64 = 4 * 1024 * 1024;

enum DecodeMsg {
    Work(usize, ObjectKey),
    Mesh(usize, ObjectKey),
    Texture(usize, ObjectKey, ClassId),
    Sprite(usize, ObjectKey),
    Done,
}

fn not_script(key: &ObjectKey) -> Result<Result<OwnedScriptData, ScriptFailure>, PlayerError> {
    Err(PlayerError::Io {
        path: key.0.clone(),
        source: std::io::Error::other("not a script decode"),
    })
}

fn not_mesh(key: &ObjectKey) -> Result<Result<DecodedMesh, String>, PlayerError> {
    Err(PlayerError::Io {
        path: key.0.clone(),
        source: std::io::Error::other("not a mesh decode"),
    })
}

fn not_texture(key: &ObjectKey) -> Result<DecodedTexture, PlayerError> {
    Err(PlayerError::Io {
        path: key.0.clone(),
        source: std::io::Error::other("not a texture decode"),
    })
}

fn not_sprite(key: &ObjectKey) -> Result<crate::player_sprites::SpriteParts, PlayerError> {
    Err(PlayerError::Io {
        path: key.0.clone(),
        source: std::io::Error::other("not a sprite decode"),
    })
}

enum EncodeMsg {
    Write {
        seq: usize,
        path: PathBuf,
        io: Option<crate::plan_io::PlanIo>,
        job: EncodeJob,
    },
    Done,
}

/// An encoder's report for one sidecar: its queue position and the write's outcome.
struct EncodeDone {
    seq: usize,
    result: Result<(), PlayerError>,
    /// The job's payload bytes, for the encode-backlog accounting.
    bytes: u64,
}

pub(super) enum EncodeJob {
    Fields {
        fields: worldrunner_unity_serialized::script_data::ScriptFields<std::sync::Arc<str>>,
        resolutions: Branches,
    },
    Bytes(Vec<u8>),
}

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

/// The owned bytes a decoded script holds: its name and the string
/// payloads of its fields, recursively. Scalar field values are fixed
/// size; only the strings grow with the data.
fn script_decoded_bytes(data: &OwnedScriptData) -> u64 {
    use worldrunner_unity_serialized::script_data::Value;
    fn value_bytes(value: &Value<std::sync::Arc<str>>) -> u64 {
        match value {
            Value::String(text) => text.len() as u64,
            Value::Array(items) => items.iter().map(value_bytes).sum(),
            Value::Struct(fields) => fields
                .iter()
                .map(|(name, value)| name.len() as u64 + value_bytes(value))
                .sum(),
            _ => 0,
        }
    }
    data.name.len() as u64
        + data
            .fields
            .iter()
            .map(|(name, value)| name.len() as u64 + value_bytes(value))
            .sum::<u64>()
}

/// The class of a result, for the peak-by-class measurement: a texture
/// carries its own class; the other classes are fixed by which payload
/// decoded.
fn arrival_class(decoded: &Decoded) -> ArrivalClass {
    if decoded.mesh.is_ok() {
        return ArrivalClass::Mesh;
    }
    if let Ok(texture) = &decoded.texture {
        return match texture.class {
            ClassId::TEXTURE_2D => ArrivalClass::Texture2D,
            ClassId::TEXTURE_2D_ARRAY => ArrivalClass::Texture2DArray,
            ClassId::CUBEMAP => ArrivalClass::Cubemap,
            ClassId::TEXTURE_3D => ArrivalClass::Texture3D,
            _ => ArrivalClass::MonoBehaviour,
        };
    }
    if decoded.sprite.is_ok() {
        return ArrivalClass::Sprite;
    }
    ArrivalClass::MonoBehaviour
}

/// The classes the decode-ahead peak is measured by. Each texture class
/// gets its own peak; the other classes are singletons.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug)]
enum ArrivalClass {
    Mesh,
    Texture2D,
    Texture2DArray,
    Cubemap,
    Texture3D,
    Sprite,
    MonoBehaviour,
}

impl ArrivalClass {
    fn name(self) -> &'static str {
        match self {
            ArrivalClass::Mesh => "Mesh",
            ArrivalClass::Texture2D => "Texture2D",
            ArrivalClass::Texture2DArray => "Texture2DArray",
            ArrivalClass::Cubemap => "Cubemap",
            ArrivalClass::Texture3D => "Texture3D",
            ArrivalClass::Sprite => "Sprite",
            ArrivalClass::MonoBehaviour => "MonoBehaviour",
        }
    }

    fn index(self) -> usize {
        match self {
            ArrivalClass::Mesh => 0,
            ArrivalClass::Texture2D => 1,
            ArrivalClass::Texture2DArray => 2,
            ArrivalClass::Cubemap => 3,
            ArrivalClass::Texture3D => 4,
            ArrivalClass::Sprite => 5,
            ArrivalClass::MonoBehaviour => 6,
        }
    }

    fn from_index(index: usize) -> ArrivalClass {
        match index {
            0 => ArrivalClass::Mesh,
            1 => ArrivalClass::Texture2D,
            2 => ArrivalClass::Texture2DArray,
            3 => ArrivalClass::Cubemap,
            4 => ArrivalClass::Texture3D,
            5 => ArrivalClass::Sprite,
            _ => ArrivalClass::MonoBehaviour,
        }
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
    workers: Vec<std::thread::JoinHandle<()>>,
    encoders: Vec<std::thread::JoinHandle<()>>,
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

/// The peak live decoded bytes ahead of the admitter, by class, and the
/// peak number of decodes in flight. Recorded on the admitter: a decode
/// counts from arrival in `pending` or direct receipt until `take`
/// consumes it.
#[derive(Default)]
struct DecodeStats {
    live: u64,
    peak_live: u64,
    /// Peak live decoded bytes for each class, as the sum of that
    /// class's arrivals still live at its peak, indexed by `ArrivalClass`.
    peak_by_class: [u64; 7],
    live_by_class: [u64; 7],
    peak_in_flight: usize,
}

impl DecodeStats {
    fn note_arrival(&mut self, class: ArrivalClass, decoded_bytes: u64, in_flight: usize) {
        self.live = self.live.saturating_add(decoded_bytes);
        if self.live > self.peak_live {
            self.peak_live = self.live;
        }
        let index = class.index();
        self.live_by_class[index] = self.live_by_class[index].saturating_add(decoded_bytes);
        if self.live_by_class[index] > self.peak_by_class[index] {
            self.peak_by_class[index] = self.live_by_class[index];
        }
        if in_flight > self.peak_in_flight {
            self.peak_in_flight = in_flight;
        }
    }

    fn note_consumed(&mut self, class: ArrivalClass, decoded_bytes: u64) {
        self.live = self.live.saturating_sub(decoded_bytes);
        let index = class.index();
        self.live_by_class[index] = self.live_by_class[index].saturating_sub(decoded_bytes);
    }

    /// The per-class peaks as the harness report builds them once, at the
    /// end: class names with a non-zero peak, sorted by class name so the
    /// report stays stable.
    fn report_by_class(&self) -> std::collections::BTreeMap<&'static str, u64> {
        let mut report = std::collections::BTreeMap::new();
        for index in 0..self.peak_by_class.len() {
            let peak = self.peak_by_class[index];
            if peak > 0 {
                report.insert(ArrivalClass::from_index(index).name(), peak);
            }
        }
        report
    }
}

/// Release a scratch buffer's surplus capacity after a decode that grew
/// it past [`SCRATCH_KEEP_CAPACITY`]: clear the length first, then shrink
/// to the cap, so a large source does not leave the buffer holding a
/// 33.5 MiB free block for the rest of the run.
fn shrink_scratch(scratch: &mut Vec<u8>) {
    if scratch.capacity() > SCRATCH_KEEP_CAPACITY {
        scratch.clear();
        scratch.shrink_to(SCRATCH_KEEP_CAPACITY);
    }
}
/// The capacity a worker's scratch buffer keeps after a decode. A
/// decode that grows the buffer past this releases the surplus, so the
/// 33.5 MiB texture array does not leave every worker holding a
/// 33.5 MiB free block for the rest of the run. A buffer at or below
/// this cap keeps its capacity, so ordinary decodes never reallocate.
const SCRATCH_KEEP_CAPACITY: usize = 2 * 1024 * 1024;

/// Runs one decode message and reports it. Returns `false` on Done. The
/// worker's scratch buffer is reused across decodes on this thread: a
/// decode reads its source object bytes into it once, and the buffer's
/// capacity survives the decode up to [`SCRATCH_KEEP_CAPACITY`], so a
/// large source does not reallocate on every decode. The buffer is
/// dropped before the result is sent, so it never travels with the
/// result.
fn decode_one(
    files: &mut WorkerFiles,
    layouts: &ScriptLayouts,
    tx: &mpsc::Sender<Decoded>,
    msg: DecodeMsg,
    scratch: &mut Vec<u8>,
) -> bool {
    match msg {
        DecodeMsg::Work(seq, key) => {
            scratch.clear();
            let result = decode_script_asset_owned(files, &key.0, key.1, layouts, scratch);
            shrink_scratch(scratch);
            let _ = tx.send(Decoded {
                seq,
                result,
                mesh: not_mesh(&key),
                texture: not_texture(&key),
                sprite: not_sprite(&key),
            });
        }
        DecodeMsg::Mesh(seq, key) => {
            scratch.clear();
            let mesh = decode_mesh_owned(files, &key, scratch);
            shrink_scratch(scratch);
            let _ = tx.send(Decoded {
                seq,
                result: not_script(&key),
                mesh,
                texture: not_texture(&key),
                sprite: not_sprite(&key),
            });
        }
        DecodeMsg::Texture(seq, key, class) => {
            scratch.clear();
            let texture = crate::player_textures::decode_texture_owned(files, &key, class, scratch);
            shrink_scratch(scratch);
            let _ = tx.send(Decoded {
                seq,
                result: not_script(&key),
                mesh: not_mesh(&key),
                texture,
                sprite: not_sprite(&key),
            });
        }
        DecodeMsg::Sprite(seq, key) => {
            let sprite = crate::player_sprites::read_sprite_owned(files, &key);
            let _ = tx.send(Decoded {
                seq,
                result: not_script(&key),
                mesh: not_mesh(&key),
                texture: not_texture(&key),
                sprite,
            });
        }
        DecodeMsg::Done => return false,
    }
    true
}

/// Run decodes from a shared receiver until a `Done` message or a closed
/// channel. The receiver guard must drop before decoding: taking the message
/// in a `let` statement releases it, so the other decoders can take work
/// while this one decodes. A `while let` on the lock expression would hold
/// the guard for the whole body and serialize the pool.
fn decode_worker<F>(rx: &Arc<Mutex<Receiver<DecodeMsg>>>, mut handle: F)
where
    F: FnMut(DecodeMsg) -> bool,
{
    loop {
        // Bind the recv result first so the receiver guard drops at the end
        // of this statement, before `handle` decodes.
        let msg = rx.lock().expect("decode receiver").recv();
        let Ok(msg) = msg else { break };
        if !handle(msg) {
            break;
        }
    }
}

impl Pipeline {
    pub(super) fn new(
        data_dir: &Path,
        layouts: &ScriptLayouts,
        io: Option<&crate::plan_io::PlanIo>,
    ) -> Self {
        let (decode_tx, decode_rx) = mpsc::sync_channel::<DecodeMsg>(LOOKAHEAD * 2);
        let (decoded_tx, decoded_rx) = mpsc::channel::<Decoded>();
        let (encode_tx, encode_rx) = mpsc::sync_channel::<EncodeMsg>(LOOKAHEAD);
        let (done_tx, done_rx) = mpsc::channel::<EncodeDone>();
        // One shared metadata cache for every decoder: each worker opens its
        // own handle per path, but a file's header and object table are read
        // once and shared, instead of once per worker.
        let metadata = Arc::new(Mutex::new(std::collections::BTreeMap::<
            PathBuf,
            Arc<SerializedFile>,
        >::new()));
        let decode_rx = Arc::new(Mutex::new(decode_rx));
        let mut workers = Vec::new();
        for index in 0..DECODERS {
            let rx = decode_rx.clone();
            let tx = decoded_tx.clone();
            let dir = data_dir.to_owned();
            let layouts = layouts.clone();
            let io = io.cloned();
            let metadata = metadata.clone();
            let builder = std::thread::Builder::new().name(format!("decode-{index}"));
            workers.push(
                builder
                    .spawn(move || {
                        let mut files = WorkerFiles::with_metadata(&dir, io.as_ref(), metadata);
                        let mut scratch = Vec::new();
                        decode_worker(&rx, |msg| {
                            decode_one(&mut files, &layouts, &tx, msg, &mut scratch)
                        });
                    })
                    .expect("decode worker"),
            );
        }
        drop(decoded_tx);
        let encode_rx = Arc::new(Mutex::new(encode_rx));
        let mut encoders = Vec::new();
        for index in 0..ENCODERS {
            let rx = encode_rx.clone();
            let done = done_tx.clone();
            let builder = std::thread::Builder::new().name(format!("encode-{index}"));
            encoders.push(
                builder
                    .spawn(move || {
                        loop {
                            let msg = rx.lock().expect("encode receiver").recv();
                            match msg {
                                Ok(EncodeMsg::Write { seq, path, io, job }) => {
                                    let (result, bytes) = match job {
                                        EncodeJob::Fields {
                                            fields,
                                            resolutions,
                                        } => (
                                            sidecar::publish(&path, io.as_ref(), |out| {
                                                stream::encode_fields(out, &fields, &resolutions)
                                            }),
                                            0,
                                        ),
                                        EncodeJob::Bytes(bytes) => {
                                            let len = bytes.len() as u64;
                                            (
                                                sidecar::publish_bytes(&path, io.as_ref(), &bytes),
                                                len,
                                            )
                                        }
                                    };
                                    let _ = done.send(EncodeDone { seq, result, bytes });
                                }
                                Ok(EncodeMsg::Done) | Err(_) => break,
                            }
                        }
                    })
                    .expect("encode worker"),
            );
        }
        drop(done_tx);
        Self {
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
            stats: DecodeStats::default(),
        }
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
            if !budget_allows(self.in_flight_total, estimate, DECODE_BYTE_BUDGET)
                || !transient_allows(self.transient_total, charge, TRANSIENT_BYTE_BUDGET)
            {
                // A budget is full. Leave `next_submit` on this entry so
                // the walk consumes one result first, then this prefetch
                // resumes and submits it. A single decode larger than the
                // whole budget still goes through: with nothing in flight,
                // waiting would deadlock.
                break;
            }
            self.next_submit += 1;
            self.prefetched[seq] = true;
            self.submit_in_flight(seq, estimate);
            if self.transient.len() <= seq {
                self.transient.resize(seq + 1, 0);
            }
            self.transient[seq] = charge;
            self.transient_total = self.transient_total.saturating_add(charge);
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
            let decoded = self.pending.remove(pos).expect("position checked");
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
                Err(_) => return None,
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

    /// Correct `seq`'s charge from its estimate to the actual decoded
    /// size, adjusting the total by the difference.
    fn correct_in_flight(&mut self, seq: usize, actual: u64) {
        if let Some(charge) = self.in_flight.get_mut(seq) {
            let previous = charge.charged();
            charge.decoded = Some(actual);
            self.in_flight_total = self
                .in_flight_total
                .saturating_sub(previous)
                .saturating_add(actual);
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
    fn submit_in_flight(&mut self, seq: usize, estimate: u64) {
        if self.in_flight.len() <= seq {
            self.in_flight.resize(seq + 1, InFlightCharge::default());
        }
        self.in_flight[seq].estimate = estimate;
        self.in_flight_total = self.in_flight_total.saturating_add(estimate);
        self.in_flight_count += 1;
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
        self.in_flight_total = self.in_flight_total.saturating_sub(actual);
        *charge = InFlightCharge::default();
        self.in_flight_count = self.in_flight_count.saturating_sub(1);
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
            match self.encode_done.recv() {
                Ok(done) => {
                    self.pending_encodes = self.pending_encodes.saturating_sub(1);
                    self.note_encode_done(done.bytes);
                    self.record_encode_error(done.seq, done.result);
                }
                Err(_) => {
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
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::mpsc;
    use std::time::{Duration, Instant};

    fn test_decoded(seq: usize, bytes: usize) -> Decoded {
        let key: ObjectKey = (PathBuf::new(), 0);
        Decoded {
            seq,
            result: not_script(&key),
            mesh: Ok(Ok(DecodedMesh {
                plan: crate::player_meshes::PlanMesh {
                    name: String::new(),
                    vertex_count: 0,
                    channels: Vec::new(),
                    sub_meshes: Vec::new(),
                    index_count: 0,
                    index_format: 0,
                    bounds: crate::player_meshes::PlanBounds {
                        center: [0.0; 3],
                        extent: [0.0; 3],
                    },
                    resource: String::new(),
                    bind_poses: Vec::new(),
                },
                bytes: vec![0; bytes],
            })),
            texture: not_texture(&key),
            sprite: not_sprite(&key),
        }
    }

    fn test_script_decoded(seq: usize, string_len: usize) -> Decoded {
        let key: ObjectKey = (PathBuf::new(), 0);
        Decoded {
            seq,
            result: Ok(Ok(OwnedScriptData {
                class: None,
                name: String::new(),
                enabled: true,
                fields: vec![(
                    std::sync::Arc::<str>::from("field"),
                    worldrunner_unity_serialized::script_data::Value::String(
                        "x".repeat(string_len),
                    ),
                )],
            })),
            mesh: not_mesh(&key),
            texture: not_texture(&key),
            sprite: not_sprite(&key),
        }
    }

    #[test]
    fn decoded_bytes_charges_mesh_and_script_payloads() {
        assert_eq!(test_decoded(0, 1234).decoded_bytes(), 1234);
        // The script charge is the field name plus the string payload.
        assert_eq!(test_script_decoded(0, 10).decoded_bytes(), 5 + 10);
        let key: ObjectKey = (PathBuf::new(), 0);
        let errored = Decoded {
            seq: 0,
            result: not_script(&key),
            mesh: not_mesh(&key),
            texture: not_texture(&key),
            sprite: not_sprite(&key),
        };
        assert_eq!(errored.decoded_bytes(), 0);
    }

    #[test]
    fn budget_holds_a_prefetch_past_the_budget() {
        assert!(budget_allows(0, 100, 64));
        assert!(budget_allows(40, 20, 64));
        assert!(!budget_allows(40, 25, 64));
        assert!(!budget_allows(100, 1, 64));
    }

    #[test]
    fn budget_lets_one_item_through_with_nothing_in_flight() {
        assert!(budget_allows(0, 1_000_000, 64));
        assert!(budget_allows(0, u64::MAX, 64));
    }

    #[test]
    fn transient_charge_is_the_serialized_size_except_sprites() {
        assert_eq!(transient_charge(ClassId::MESH, 1_000), 1_000);
        assert_eq!(
            transient_charge(ClassId::TEXTURE_2D_ARRAY, 33_554_704),
            33_554_704
        );
        assert_eq!(transient_charge(ClassId::MONO_BEHAVIOUR, 500), 500);
        // A sprite decode reads only the sprite object and a placement
        // lookup, so it holds no payload transient.
        assert_eq!(transient_charge(ClassId::SPRITE, 1_000), 0);
    }

    #[test]
    fn transient_budget_holds_a_prefetch_past_the_budget() {
        assert!(transient_allows(0, 100, 64));
        assert!(transient_allows(40, 20, 64));
        assert!(!transient_allows(40, 25, 64));
        assert!(!transient_allows(100, 1, 64));
    }

    #[test]
    fn transient_budget_lets_one_item_through_with_nothing_held() {
        assert!(transient_allows(0, 1_000_000, 64));
        assert!(transient_allows(0, u64::MAX, 64));
    }

    #[test]
    fn transient_budget_zero_charge_never_blocks() {
        assert!(transient_allows(u64::MAX, 0, 64));
        assert!(transient_allows(100, 0, 64));
    }
    #[test]
    fn budget_zero_estimate_never_blocks() {
        assert!(budget_allows(u64::MAX, 0, 64));
        assert!(budget_allows(100, 0, 64));
    }

    #[test]
    fn charge_correction_replaces_estimate_with_actual() {
        let mut charge = InFlightCharge {
            estimate: 10,
            decoded: None,
        };
        assert_eq!(charge.charged(), 10);
        charge.decoded = Some(70);
        assert_eq!(charge.charged(), 70);
        charge.decoded = Some(0);
        assert_eq!(charge.charged(), 0);
    }

    #[test]
    fn stats_peak_live_by_class_and_in_flight() {
        let mut stats = DecodeStats::default();
        stats.note_arrival(ArrivalClass::Mesh, 100, 3);
        stats.note_arrival(ArrivalClass::Texture2D, 250, 4);
        assert_eq!(stats.peak_live, 350);
        assert_eq!(stats.report_by_class().get("Mesh"), Some(&100));
        assert_eq!(stats.report_by_class().get("Texture2D"), Some(&250));
        assert_eq!(stats.peak_in_flight, 4);
        stats.note_consumed(ArrivalClass::Mesh, 100);
        assert_eq!(stats.live, 250);
        assert_eq!(stats.peak_live, 350);
    }

    #[test]
    fn stats_consumption_releases_live_bytes() {
        let mut stats = DecodeStats::default();
        stats.note_arrival(ArrivalClass::Mesh, 100, 1);
        stats.note_consumed(ArrivalClass::Mesh, 100);
        assert_eq!(stats.live, 0);
        stats.note_arrival(ArrivalClass::Mesh, 40, 1);
        assert_eq!(stats.live, 40);
        assert_eq!(stats.peak_live, 100);
    }

    /// A zero-estimate decode counts as in flight from submit, before it
    /// arrives: the running counter takes +1 at submit whatever the
    /// estimate, so the peak in-flight sees it before any arrival.
    #[test]
    fn zero_estimate_counts_as_in_flight_from_submit() {
        let mut pipe = Pipeline {
            decode_tx: mpsc::sync_channel::<DecodeMsg>(1).0,
            encode_tx: mpsc::sync_channel::<EncodeMsg>(1).0,
            decode_rx: mpsc::channel::<Decoded>().1,
            encode_done: mpsc::channel::<EncodeDone>().1,
            workers: Vec::new(),
            encoders: Vec::new(),
            io: None,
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
            stats: DecodeStats::default(),
        };
        pipe.submit_in_flight(0, 0);
        assert_eq!(pipe.in_flight_count, 1);
        let mut stats = DecodeStats::default();
        stats.note_arrival(ArrivalClass::Mesh, 0, pipe.in_flight_count);
        assert_eq!(stats.peak_in_flight, 1);
        pipe.release_in_flight(&test_decoded(0, 0));
        assert_eq!(pipe.in_flight_count, 0);
    }

    /// A scratch buffer that grew past the keep capacity after a large
    /// decode releases its surplus, so the worker does not keep a
    /// 33.5 MiB free block for the rest of the run. A buffer at or
    /// below the cap keeps its capacity.
    #[test]
    fn scratch_shrinks_past_the_keep_capacity() {
        let mut scratch = vec![0u8; 33_554_704];
        shrink_scratch(&mut scratch);
        assert_eq!(scratch.len(), 0);
        assert!(scratch.capacity() <= SCRATCH_KEEP_CAPACITY);
        let mut small = vec![0u8; 1024];
        shrink_scratch(&mut small);
        assert_eq!(small.len(), 1024);
        assert_eq!(small.capacity(), 1024);
    }

    /// A submission over the encode backlog budget waits for an encoder
    /// completion before handing off: with a 33.5 MiB backlog already
    /// counted, `encode_bytes` blocks until a done arrives, then the
    /// backlog falls by the released amount and the new payload is
    /// counted. Without the wait, the submission would return at once
    /// with the backlog still at the old total.
    #[test]
    fn encode_bytes_waits_when_backlog_is_over_budget() {
        // Capacities roomy enough for shutdown's Done messages (8 decode
        // plus 4 encode), which Drop sends before joining.
        let (encode_tx, _encode_rx) = mpsc::sync_channel::<EncodeMsg>(8);
        let (done_tx, done_rx) = mpsc::channel::<EncodeDone>();
        let mut pipe = Pipeline {
            decode_tx: mpsc::sync_channel::<DecodeMsg>(16).0,
            encode_tx,
            decode_rx: mpsc::channel::<Decoded>().1,
            encode_done: done_rx,
            workers: Vec::new(),
            encoders: Vec::new(),
            io: None,
            next_submit: 0,
            prefetched: Vec::new(),
            pending: VecDeque::new(),
            pending_encodes: 1,
            encode_backlog: 33_554_704,
            first_encode_error: None,
            in_flight: Vec::new(),
            in_flight_total: 0,
            in_flight_count: 0,
            transient: Vec::new(),
            transient_total: 0,
            stats: DecodeStats::default(),
        };
        let (started_tx, started_rx) = mpsc::sync_channel::<()>(1);
        let submit = std::thread::spawn(move || {
            let _ = started_tx.send(());
            pipe.encode_bytes(1, PathBuf::new(), vec![7u8; 16]);
            pipe
        });
        let _ = started_rx.recv().expect("submitter started");
        std::thread::sleep(Duration::from_millis(200));
        assert!(
            !submit.is_finished(),
            "submission must wait while the backlog is over budget"
        );
        let _ = done_tx.send(EncodeDone {
            seq: 0,
            result: Ok(()),
            bytes: 33_554_704,
        });
        let mut pipe = submit.join().expect("submitter join");
        assert_eq!(pipe.pending_encodes, 1);
        assert_eq!(pipe.encode_backlog, 16);
        // Release the handed-off job before dropping: Drop drains
        // `pending_encodes` from `encode_done` and would block.
        let _ = done_tx.send(EncodeDone {
            seq: 1,
            result: Ok(()),
            bytes: 16,
        });
        drop(done_tx);
        drop(pipe);
    }

    /// A handed-off `Bytes` job holds its payload in the encode backlog
    /// until the encoder reports it, then the backlog returns to zero:
    /// the admitter must not keep a consumed decode's bytes after handing
    /// them off, and the completion must release exactly the handed-off
    /// amount.
    #[test]
    fn encode_backlog_releases_on_encoder_completion() {
        let mut pipe = Pipeline {
            decode_tx: mpsc::sync_channel::<DecodeMsg>(1).0,
            encode_tx: mpsc::sync_channel::<EncodeMsg>(1).0,
            decode_rx: mpsc::channel::<Decoded>().1,
            encode_done: mpsc::channel::<EncodeDone>().1,
            workers: Vec::new(),
            encoders: Vec::new(),
            io: None,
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
            stats: DecodeStats::default(),
        };
        pipe.note_encode(33_554_704);
        assert_eq!(pipe.encode_backlog, 33_554_704);
        pipe.note_encode_done(33_554_704);
        assert_eq!(pipe.encode_backlog, 0);
        // A completion for more than was handed off cannot underflow.
        pipe.note_encode_done(1);
        assert_eq!(pipe.encode_backlog, 0);
    }

    /// An arrived sprite keeps a non-zero charge until consumed, then
    /// the total returns to 0: the live-byte accounting must not treat
    /// an arrived sprite as holding nothing.
    #[test]
    fn arrived_sprite_keeps_a_non_zero_charge_until_consumed() {
        let mut stats = DecodeStats::default();
        let charge = Pipeline::sprite_decoded_bytes();
        assert_ne!(charge, 0);
        stats.note_arrival(ArrivalClass::Sprite, charge, 1);
        assert_ne!(stats.live, 0);
        stats.note_consumed(ArrivalClass::Sprite, charge);
        assert_eq!(stats.live, 0);
    }

    /// Two decoders must be able to run work at the same time. Each unit of
    /// work waits until the other worker has also started its work, so the
    /// test only passes when the shared receiver is not held across a
    /// decode. With the guard held (the `while let` shape), the second
    /// worker blocks on the lock, the first times out alone, and the
    /// observation recorded here fails.
    #[test]
    fn decode_workers_run_concurrently() {
        let (tx, rx) = mpsc::sync_channel::<DecodeMsg>(8);
        let rx = Arc::new(Mutex::new(rx));
        let started = Arc::new(AtomicUsize::new(0));
        let observed = Arc::new(Mutex::new(Vec::new()));
        let mut handles = Vec::new();
        for _ in 0..2 {
            let rx = rx.clone();
            let started = started.clone();
            let observed = observed.clone();
            handles.push(std::thread::spawn(move || {
                decode_worker(&rx, |msg| {
                    if matches!(msg, DecodeMsg::Done) {
                        return false;
                    }
                    // Wait until the other worker has also started its work.
                    started.fetch_add(1, Ordering::SeqCst);
                    let deadline = Instant::now() + Duration::from_secs(10);
                    let mut saw_other = false;
                    while Instant::now() < deadline {
                        if started.load(Ordering::SeqCst) >= 2 {
                            saw_other = true;
                            break;
                        }
                        std::thread::sleep(Duration::from_millis(5));
                    }
                    observed.lock().expect("observed").push(saw_other);
                    saw_other
                });
            }));
        }
        let _ = tx.send(DecodeMsg::Work(0, (PathBuf::new(), 0)));
        let _ = tx.send(DecodeMsg::Work(1, (PathBuf::new(), 0)));
        let _ = tx.send(DecodeMsg::Done);
        let _ = tx.send(DecodeMsg::Done);
        for handle in handles {
            handle.join().expect("decode worker");
        }
        let seen = observed.lock().expect("observed");
        assert_eq!(seen.len(), 2, "both workers handled a unit of work");
        assert!(
            seen.iter().all(|saw| *saw),
            "each worker saw the other running concurrently: {seen:?}"
        );
    }

    fn io_error(marker: &str) -> PlayerError {
        PlayerError::Io {
            path: PathBuf::from(marker),
            source: std::io::Error::other(marker),
        }
    }

    fn error_path(error: &PlayerError) -> String {
        match error {
            PlayerError::Io { path, .. } => path.to_string_lossy().into_owned(),
            other => panic!("expected an Io error, got {other:?}"),
        }
    }

    fn encode_test_pipeline(
        done_rx: mpsc::Receiver<EncodeDone>,
        pending_encodes: usize,
        encode_backlog: u64,
    ) -> Pipeline {
        Pipeline {
            decode_tx: mpsc::sync_channel::<DecodeMsg>(16).0,
            encode_tx: mpsc::sync_channel::<EncodeMsg>(8).0,
            decode_rx: mpsc::channel::<Decoded>().1,
            encode_done: done_rx,
            workers: Vec::new(),
            encoders: Vec::new(),
            io: None,
            next_submit: 0,
            prefetched: Vec::new(),
            pending: VecDeque::new(),
            pending_encodes,
            encode_backlog,
            first_encode_error: None,
            in_flight: Vec::new(),
            in_flight_total: 0,
            in_flight_count: 0,
            transient: Vec::new(),
            transient_total: 0,
            stats: DecodeStats::default(),
        }
    }

    /// An encoder error delivered while `encode_bytes` waits on the
    /// backlog must survive into `drain_encodes`: the wait consumes the
    /// completion, but the plan still returns that sidecar's error.
    #[test]
    fn encode_error_during_backlog_wait_surfaces_from_drain_encodes() {
        let (done_tx, done_rx) = mpsc::channel::<EncodeDone>();
        let mut pipe = encode_test_pipeline(done_rx, 1, 33_554_704);
        let (started_tx, started_rx) = mpsc::sync_channel::<()>(1);
        let submit = std::thread::spawn(move || {
            let _ = started_tx.send(());
            pipe.encode_bytes(1, PathBuf::new(), vec![7u8; 16]);
            pipe
        });
        let _ = started_rx.recv().expect("submitter started");
        std::thread::sleep(Duration::from_millis(200));
        assert!(!submit.is_finished(), "submission must wait on the backlog");
        let _ = done_tx.send(EncodeDone {
            seq: 0,
            result: Err(io_error("wait-error")),
            bytes: 33_554_704,
        });
        let mut pipe = submit.join().expect("submitter join");
        assert_eq!(pipe.pending_encodes, 1);
        assert_eq!(pipe.encode_backlog, 16);
        let _ = done_tx.send(EncodeDone {
            seq: 1,
            result: Ok(()),
            bytes: 16,
        });
        drop(done_tx);
        let error = pipe.drain_encodes().expect_err("wait error must surface");
        assert_eq!(error_path(&error), "wait-error");
    }

    /// The wait's error is kept with the lowest-seq rule: a lower seq
    /// seen in the wait beats a higher seq seen in the drain.
    #[test]
    fn drain_encodes_returns_lower_seq_error_seen_during_wait() {
        let (done_tx, done_rx) = mpsc::channel::<EncodeDone>();
        let mut pipe = encode_test_pipeline(done_rx, 2, 33_554_704);
        let (started_tx, started_rx) = mpsc::sync_channel::<()>(1);
        let submit = std::thread::spawn(move || {
            let _ = started_tx.send(());
            pipe.encode_bytes(9, PathBuf::new(), vec![7u8; 16]);
            pipe
        });
        let _ = started_rx.recv().expect("submitter started");
        std::thread::sleep(Duration::from_millis(200));
        assert!(!submit.is_finished(), "submission must wait on the backlog");
        let _ = done_tx.send(EncodeDone {
            seq: 2,
            result: Err(io_error("wait-seq2")),
            bytes: 33_554_704,
        });
        let mut pipe = submit.join().expect("submitter join");
        let _ = done_tx.send(EncodeDone {
            seq: 5,
            result: Err(io_error("drain-seq5")),
            bytes: 0,
        });
        let _ = done_tx.send(EncodeDone {
            seq: 9,
            result: Ok(()),
            bytes: 16,
        });
        drop(done_tx);
        let error = pipe
            .drain_encodes()
            .expect_err("an encode error must surface");
        assert_eq!(error_path(&error), "wait-seq2");
    }

    /// A lower seq seen in the drain beats a higher seq seen in the
    /// wait: the wait's recorded error must not win unconditionally.
    #[test]
    fn drain_encodes_prefers_lower_seq_error_in_drain_over_wait_error() {
        let (done_tx, done_rx) = mpsc::channel::<EncodeDone>();
        let mut pipe = encode_test_pipeline(done_rx, 2, 33_554_704);
        let (started_tx, started_rx) = mpsc::sync_channel::<()>(1);
        let submit = std::thread::spawn(move || {
            let _ = started_tx.send(());
            pipe.encode_bytes(9, PathBuf::new(), vec![7u8; 16]);
            pipe
        });
        let _ = started_rx.recv().expect("submitter started");
        std::thread::sleep(Duration::from_millis(200));
        assert!(!submit.is_finished(), "submission must wait on the backlog");
        let _ = done_tx.send(EncodeDone {
            seq: 5,
            result: Err(io_error("wait-seq5")),
            bytes: 33_554_704,
        });
        let mut pipe = submit.join().expect("submitter join");
        let _ = done_tx.send(EncodeDone {
            seq: 2,
            result: Err(io_error("drain-seq2")),
            bytes: 0,
        });
        let _ = done_tx.send(EncodeDone {
            seq: 9,
            result: Ok(()),
            bytes: 16,
        });
        drop(done_tx);
        let error = pipe
            .drain_encodes()
            .expect_err("an encode error must surface");
        assert_eq!(error_path(&error), "drain-seq2");
    }

    /// A small completion that leaves the backlog over budget does not
    /// release the submission: the wait loops for a second completion
    /// that actually brings the backlog under budget.
    #[test]
    fn encode_bytes_waits_for_second_completion_when_backlog_stays_over_budget() {
        let (done_tx, done_rx) = mpsc::channel::<EncodeDone>();
        let mut pipe = encode_test_pipeline(done_rx, 2, 33_554_704);
        let (started_tx, started_rx) = mpsc::sync_channel::<()>(1);
        let submit = std::thread::spawn(move || {
            let _ = started_tx.send(());
            pipe.encode_bytes(2, PathBuf::new(), vec![7u8; 16]);
            pipe
        });
        let _ = started_rx.recv().expect("submitter started");
        std::thread::sleep(Duration::from_millis(200));
        assert!(!submit.is_finished(), "submission must wait on the backlog");
        let _ = done_tx.send(EncodeDone {
            seq: 0,
            result: Ok(()),
            bytes: 16,
        });
        std::thread::sleep(Duration::from_millis(200));
        assert!(
            !submit.is_finished(),
            "a 16-byte completion leaves the backlog over budget, so the submission still waits"
        );
        let _ = done_tx.send(EncodeDone {
            seq: 1,
            result: Ok(()),
            bytes: 33_554_688,
        });
        let mut pipe = submit.join().expect("submitter join");
        assert_eq!(pipe.pending_encodes, 1);
        assert_eq!(pipe.encode_backlog, 16);
        let _ = done_tx.send(EncodeDone {
            seq: 2,
            result: Ok(()),
            bytes: 16,
        });
        drop(done_tx);
        drop(pipe);
    }

    /// When the encoder thread ends, the backlog wait stops instead of
    /// blocking forever, and the plan reports the ended thread.
    #[test]
    fn encode_bytes_stops_waiting_when_encoder_thread_ends() {
        let (done_tx, done_rx) = mpsc::channel::<EncodeDone>();
        let mut pipe = encode_test_pipeline(done_rx, 1, 33_554_704);
        drop(done_tx);
        pipe.encode_bytes(1, PathBuf::new(), vec![7u8; 16]);
        assert_eq!(pipe.pending_encodes, 2);
        let error = pipe
            .drain_encodes()
            .expect_err("ended encoder must surface");
        assert_eq!(error_path(&error), "");
        assert!(
            format!("{error}").contains("encoder thread ended"),
            "got: {error}"
        );
    }
}
