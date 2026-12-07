use std::{
    fs::{self, File},
    io::{self, BufWriter, Write},
    path::Path,
    sync::atomic::{AtomicU64, Ordering},
};

use crate::{PlayerError, plan_io::PlanIo};

/// Expose the payload only when encoding and the final flush succeed.
pub(super) fn publish(
    path: &Path,
    io: Option<&PlanIo>,
    encode: impl FnOnce(&mut BufWriter<TimedFile<'_>>) -> io::Result<()>,
) -> Result<(), PlayerError> {
    static SEQUENCE: AtomicU64 = AtomicU64::new(0);
    let parent = path.parent().expect("resource sidecar directory");
    let temporary = parent.join(format!(
        ".script-{}-{}.tmp",
        std::process::id(),
        SEQUENCE.fetch_add(1, Ordering::Relaxed),
    ));
    let io_error = |source| PlayerError::Io {
        path: path.to_owned(),
        source,
    };
    let file = timed(io, || {
        fs::create_dir_all(parent)?;
        File::create_new(&temporary)
    })
    .map_err(io_error)?;
    let mut output = BufWriter::with_capacity(128 * 1024, TimedFile { file, io });
    let written = encode(&mut output).and_then(|()| output.flush());
    // Close before renaming, and don't flush more of a failed encoding on drop.
    drop(output.into_parts());
    let result = written.and_then(|()| timed(io, || fs::rename(&temporary, path)));
    if result.is_err() {
        let _ = fs::remove_file(temporary);
    }
    result.map_err(io_error)
}

/// Time only file operations, below the encoding buffer.
pub(super) struct TimedFile<'a> {
    file: File,
    io: Option<&'a PlanIo>,
}

impl Write for TimedFile<'_> {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        timed(self.io, || self.file.write(bytes))
    }

    fn write_all(&mut self, bytes: &[u8]) -> io::Result<()> {
        timed(self.io, || self.file.write_all(bytes))
    }

    fn flush(&mut self) -> io::Result<()> {
        timed(self.io, || self.file.flush())
    }
}

fn timed<T>(io: Option<&PlanIo>, work: impl FnOnce() -> T) -> T {
    if let Some(io) = io {
        io.write(work)
    } else {
        work()
    }
}
