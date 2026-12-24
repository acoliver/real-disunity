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
    write_temp(path, io, |output| {
        encode(output).and_then(|()| output.flush())
    })
}

/// Publishes raw bytes the same way: write to a temporary file in the same
/// directory, then rename, so a failure leaves no partial sidecar behind.
pub(super) fn publish_bytes(
    path: &Path,
    io: Option<&PlanIo>,
    bytes: &[u8],
) -> Result<(), PlayerError> {
    write_temp(path, io, |output| {
        output.write_all(bytes).and_then(|()| output.flush())
    })
}

fn write_temp(
    path: &Path,
    io: Option<&PlanIo>,
    write: impl FnOnce(&mut BufWriter<TimedFile<'_>>) -> io::Result<()>,
) -> Result<(), PlayerError> {
    static SEQUENCE: AtomicU64 = AtomicU64::new(0);
    let parent = path.parent().ok_or_else(|| PlayerError::Io {
        path: path.to_owned(),
        source: io::Error::new(io::ErrorKind::InvalidInput, "resource path has no parent"),
    })?;
    let temporary = parent.join(format!(
        ".sidecar-{}-{}.tmp",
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
    let written = write(&mut output);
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

#[cfg(test)]
mod tests {
    use std::path::Path;

    use crate::PlayerError;

    use super::write_temp;

    #[test]
    fn path_without_parent_returns_invalid_input_with_path() {
        let path = Path::new("");
        let error = write_temp(path, None, |_| Ok(())).expect_err("empty path has no parent");
        let PlayerError::Io {
            path: found,
            source,
        } = error
        else {
            panic!("expected an I/O error");
        };
        assert_eq!(found, path);
        assert_eq!(source.kind(), std::io::ErrorKind::InvalidInput);
    }
}
