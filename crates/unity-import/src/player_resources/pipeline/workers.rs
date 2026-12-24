//! The pipeline's worker threads: the messages they take and the loops they run.

use std::{
    any::Any,
    collections::BTreeMap,
    panic::{AssertUnwindSafe, catch_unwind},
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex,
        mpsc::{Receiver, Sender},
    },
};

use super::{Decoded, DecodedTexture};
use crate::{
    plan_io::PlanIo,
    player_files::WorkerFiles,
    player_meshes::{DecodedMesh, decode_mesh_owned},
    player_resources::{ObjectKey, PlayerError, sidecar},
    player_scripts::{OwnedScriptData, ScriptFailure, decode_script_asset_owned},
    player_values::{stream, stream_references::Branches},
};
use worldrunner_unity_serialized::script_data::ScriptLayouts;
use worldrunner_unity_serialized::{ClassId, SerializedFile};

/// Headers and object tables read once and shared by every decoder.
pub(super) type SharedMetadata = Arc<Mutex<BTreeMap<PathBuf, Arc<SerializedFile>>>>;

pub(super) enum DecodeMsg {
    Work(usize, ObjectKey),
    Mesh(usize, ObjectKey),
    Texture(usize, ObjectKey, ClassId),
    Sprite(usize, ObjectKey),
    Done,
}

impl DecodeMsg {
    /// The queue position and object to decode, or `None` for `Done`.
    fn target(&self) -> Option<(usize, ObjectKey)> {
        match self {
            Self::Work(seq, key)
            | Self::Mesh(seq, key)
            | Self::Texture(seq, key, _)
            | Self::Sprite(seq, key) => Some((*seq, key.clone())),
            Self::Done => None,
        }
    }
}

fn panic_text(payload: &(dyn Any + Send)) -> &str {
    if let Some(text) = payload.downcast_ref::<&str>() {
        text
    } else if let Some(text) = payload.downcast_ref::<String>() {
        text
    } else {
        "unknown panic"
    }
}

/// The result of a decode that panicked: every payload is the same error.
fn panicked_decode(seq: usize, key: &ObjectKey, message: &str) -> Decoded {
    let error = || PlayerError::Io {
        path: key.0.clone(),
        source: std::io::Error::other(format!("decoder panicked on object {}: {message}", key.1)),
    };
    Decoded {
        seq,
        result: Err(error()),
        mesh: Err(error()),
        texture: Err(error()),
        sprite: Err(error()),
    }
}

pub(super) fn not_script(
    key: &ObjectKey,
) -> Result<Result<OwnedScriptData, ScriptFailure>, PlayerError> {
    Err(PlayerError::Io {
        path: key.0.clone(),
        source: std::io::Error::other("not a script decode"),
    })
}

pub(super) fn not_mesh(key: &ObjectKey) -> Result<Result<DecodedMesh, String>, PlayerError> {
    Err(PlayerError::Io {
        path: key.0.clone(),
        source: std::io::Error::other("not a mesh decode"),
    })
}

pub(super) fn not_texture(key: &ObjectKey) -> Result<DecodedTexture, PlayerError> {
    Err(PlayerError::Io {
        path: key.0.clone(),
        source: std::io::Error::other("not a texture decode"),
    })
}

pub(super) fn not_sprite(
    key: &ObjectKey,
) -> Result<crate::player_sprites::SpriteParts, PlayerError> {
    Err(PlayerError::Io {
        path: key.0.clone(),
        source: std::io::Error::other("not a sprite decode"),
    })
}

pub(super) enum EncodeMsg {
    Write {
        seq: usize,
        path: PathBuf,
        io: Option<crate::plan_io::PlanIo>,
        job: EncodeJob,
    },
    Done,
}

/// An encoder's report for one sidecar: its queue position and the write's outcome.
pub(super) struct EncodeDone {
    pub(super) seq: usize,
    pub(super) result: Result<(), PlayerError>,
    /// The job's payload bytes, for the encode-backlog accounting.
    pub(super) bytes: u64,
}

pub(in crate::player_resources) enum EncodeJob {
    Fields {
        fields: worldrunner_unity_serialized::script_data::ScriptFields<std::sync::Arc<str>>,
        resolutions: Branches,
    },
    Bytes(Vec<u8>),
}

/// Release a scratch buffer's surplus capacity after a decode that grew
/// it past [`SCRATCH_KEEP_CAPACITY`]: clear the length first, then shrink
/// to the cap, so a large source does not leave the buffer holding a
/// 33.5 MiB free block for the rest of the run.
pub(super) fn shrink_scratch(scratch: &mut Vec<u8>) {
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
pub(super) const SCRATCH_KEEP_CAPACITY: usize = 2 * 1024 * 1024;

/// Runs one decode message. Returns `None` on Done. The worker's scratch
/// buffer is reused across decodes on this thread: a decode reads its source
/// object bytes into it once, and the buffer's capacity survives the decode
/// up to [`SCRATCH_KEEP_CAPACITY`], so a large source does not reallocate on
/// every decode. The buffer never travels with the result.
fn decode_one(
    files: &mut WorkerFiles,
    layouts: &ScriptLayouts,
    msg: DecodeMsg,
    scratch: &mut Vec<u8>,
) -> Option<Decoded> {
    scratch.clear();
    let decoded = match msg {
        DecodeMsg::Work(seq, key) => Decoded {
            seq,
            result: decode_script_asset_owned(files, &key.0, key.1, layouts, scratch),
            mesh: not_mesh(&key),
            texture: not_texture(&key),
            sprite: not_sprite(&key),
        },
        DecodeMsg::Mesh(seq, key) => Decoded {
            seq,
            result: not_script(&key),
            mesh: decode_mesh_owned(files, &key, scratch),
            texture: not_texture(&key),
            sprite: not_sprite(&key),
        },
        DecodeMsg::Texture(seq, key, class) => Decoded {
            seq,
            result: not_script(&key),
            mesh: not_mesh(&key),
            texture: crate::player_textures::decode_texture_owned(files, &key, class, scratch),
            sprite: not_sprite(&key),
        },
        DecodeMsg::Sprite(seq, key) => Decoded {
            seq,
            result: not_script(&key),
            mesh: not_mesh(&key),
            texture: not_texture(&key),
            sprite: crate::player_sprites::read_sprite_owned(files, &key),
        },
        DecodeMsg::Done => return None,
    };
    shrink_scratch(scratch);
    Some(decoded)
}

fn lock_receiver<T>(receiver: &Mutex<Receiver<T>>) -> std::sync::MutexGuard<'_, Receiver<T>> {
    // The guard covers only recv; workers decode after releasing it.
    receiver
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// Run decodes from a shared receiver until a `Done` message or a closed
/// channel. The receiver guard must drop before decoding: taking the message
/// in a `let` statement releases it, so the other decoders can take work
/// while this one decodes. A `while let` on the lock expression would hold
/// the guard for the whole body and serialize the pool.
pub(super) fn decode_worker<F>(rx: &Arc<Mutex<Receiver<DecodeMsg>>>, mut handle: F)
where
    F: FnMut(DecodeMsg) -> bool,
{
    loop {
        // Bind the recv result first so the receiver guard drops at the end
        // of this statement, before `handle` decodes.
        let msg = lock_receiver(rx).recv();
        let Ok(msg) = msg else { break };
        if !handle(msg) {
            break;
        }
    }
}

/// Decode messages and send each result until `decode` returns `None`. A panic
/// in `decode` becomes that object's error and the worker keeps running, so
/// the admitter never waits for a result that cannot arrive. `decode` must not
/// carry half-updated state into its next call.
pub(super) fn run_decoder(
    rx: &Arc<Mutex<Receiver<DecodeMsg>>>,
    tx: &Sender<Decoded>,
    mut decode: impl FnMut(DecodeMsg) -> Option<Decoded>,
) {
    decode_worker(rx, |msg| {
        let Some((seq, key)) = msg.target() else {
            return false;
        };
        let decoded = match catch_unwind(AssertUnwindSafe(|| decode(msg))) {
            Ok(Some(decoded)) => decoded,
            Ok(None) => return false,
            Err(payload) => panicked_decode(seq, &key, panic_text(payload.as_ref())),
        };
        let _ = tx.send(decoded);
        true
    });
}

/// The body of one decoder thread.
pub(super) fn decoder_body(
    dir: PathBuf,
    layouts: ScriptLayouts,
    io: Option<PlanIo>,
    metadata: SharedMetadata,
    rx: Arc<Mutex<Receiver<DecodeMsg>>>,
    tx: Sender<Decoded>,
) -> impl FnOnce() + Send + 'static {
    move || {
        // Taken for each decode and put back after it, so a panic drops the
        // open files and scratch buffer it may have left half-updated.
        let mut state = None;
        run_decoder(&rx, &tx, |msg| {
            let (mut files, mut scratch) = state.take().unwrap_or_else(|| {
                let files = WorkerFiles::with_metadata(&dir, io.as_ref(), metadata.clone());
                (files, Vec::new())
            });
            let decoded = decode_one(&mut files, &layouts, msg, &mut scratch);
            state = Some((files, scratch));
            decoded
        });
    }
}

/// Write one sidecar.
pub(super) fn write_job(
    path: &Path,
    io: Option<&PlanIo>,
    job: EncodeJob,
) -> Result<(), PlayerError> {
    match job {
        EncodeJob::Fields {
            fields,
            resolutions,
        } => sidecar::publish(path, io, |out| {
            stream::encode_fields(out, &fields, &resolutions)
        }),
        EncodeJob::Bytes(bytes) => sidecar::publish_bytes(path, io, &bytes),
    }
}

/// Write jobs and report each outcome until a `Done` message or a closed
/// channel. A panic in `write` is reported as that job's error.
pub(super) fn run_encoder(
    rx: &Mutex<Receiver<EncodeMsg>>,
    done: &Sender<EncodeDone>,
    mut write: impl FnMut(&Path, Option<&PlanIo>, EncodeJob) -> Result<(), PlayerError>,
) {
    loop {
        // Bind the message first so the receiver guard drops before the write.
        let msg = lock_receiver(rx).recv();
        let Ok(EncodeMsg::Write { seq, path, io, job }) = msg else {
            break;
        };
        // Only raw payloads count towards the encode backlog.
        let bytes = match &job {
            EncodeJob::Fields { .. } => 0,
            EncodeJob::Bytes(bytes) => bytes.len() as u64,
        };
        let result = catch_unwind(AssertUnwindSafe(|| write(&path, io.as_ref(), job)))
            .unwrap_or_else(|payload| {
                let message = panic_text(payload.as_ref());
                Err(PlayerError::Io {
                    path: path.clone(),
                    source: std::io::Error::other(format!("encoder panicked: {message}")),
                })
            });
        let _ = done.send(EncodeDone { seq, result, bytes });
    }
}
