use std::{
    fs::{self, Metadata},
    hash::{DefaultHasher, Hash, Hasher},
    io,
    path::{Path, PathBuf},
    time::SystemTime,
};

use serde::{Deserialize, Serialize};

pub(in crate::player) struct Input<'a> {
    pub(in crate::player) data: &'a Path,
    pub(in crate::player) layout: &'a [u8],
    pub(in crate::player) revision: u32,
    pub(in crate::player) build: BuildIdentity,
}

#[derive(Hash)]
pub(in crate::player) struct BuildIdentity {
    path: PathBuf,
    stamp: FileStamp,
}

impl BuildIdentity {
    pub(in crate::player) fn current() -> io::Result<Self> {
        let path = std::env::current_exe()?;
        let stamp = FileStamp::of(&fs::metadata(&path)?)?;
        Ok(Self { path, stamp })
    }

    #[cfg(test)]
    pub(super) fn test(path: &str, bytes: u64) -> Self {
        Self {
            path: PathBuf::from(path),
            stamp: FileStamp {
                bytes,
                modified: SystemTime::UNIX_EPOCH,
            },
        }
    }
}

impl Input<'_> {
    pub(super) fn key(&self) -> io::Result<String> {
        let mut state = DefaultHasher::new();
        (
            self.revision,
            &self.build,
            self.layout,
            self.data,
            std::path::absolute(self.data)?,
            self.data.canonicalize()?,
        )
            .hash(&mut state);
        // External resolution searches the data root first and Resources second. Streams
        // are siblings of their serialized file. Include all file names in both locations
        // so an added file that changes lookup precedence also changes the key.
        input_files(self.data)?.hash(&mut state);
        input_files(&self.data.join("Resources"))?.hash(&mut state);
        Ok(format!("{:016x}", state.finish()))
    }
}

#[derive(Deserialize, Serialize, Debug, PartialEq, Eq, Hash)]
pub(super) struct FileStamp {
    bytes: u64,
    modified: SystemTime,
}

impl FileStamp {
    fn of(meta: &Metadata) -> io::Result<Self> {
        Ok(Self {
            bytes: meta.len(),
            modified: meta.modified()?,
        })
    }
}

#[derive(Hash)]
struct InputFile {
    path: PathBuf,
    target: Option<PathBuf>,
    stamp: FileStamp,
}

fn input_files(directory: &Path) -> io::Result<Vec<InputFile>> {
    let entries = match fs::read_dir(directory) {
        Ok(entries) => entries,
        Err(error)
            if matches!(
                error.kind(),
                io::ErrorKind::NotFound | io::ErrorKind::NotADirectory
            ) =>
        {
            return Ok(Vec::new());
        }
        Err(error) => return Err(error),
    };
    let mut files = Vec::new();
    for entry in entries {
        let entry = entry?;
        let path = entry.path();
        let kind = entry.file_type()?;
        if !kind.is_file() && !kind.is_symlink() {
            continue;
        }
        let meta = match fs::metadata(&path) {
            Ok(meta) if meta.is_file() => meta,
            Ok(_) => continue,
            Err(error) if kind.is_symlink() && error.kind() == io::ErrorKind::NotFound => continue,
            Err(error) => return Err(error),
        };
        let target = kind.is_symlink().then(|| path.canonicalize()).transpose()?;
        files.push(InputFile {
            path,
            target,
            stamp: FileStamp::of(&meta)?,
        });
    }
    files.sort_unstable_by(|a, b| a.path.cmp(&b.path));
    Ok(files)
}

/// Inventory the catalog and its generated sidecars without reading payload bytes.
pub(super) fn inventory(root: &Path) -> io::Result<Vec<(PathBuf, FileStamp)>> {
    let catalog = Path::new(super::CATALOG);
    let mut files = vec![(catalog.to_owned(), output_stamp(&root.join(catalog))?)];
    for subdir in ["prefabs", "resources"] {
        let dir = root.join(subdir);
        match dir.symlink_metadata() {
            Ok(meta) if meta.is_dir() => (),
            Err(error) if error.kind() == io::ErrorKind::NotFound => continue,
            _ => return Err(invalid_output(&dir)),
        }
        for entry in fs::read_dir(dir)? {
            let entry = entry?;
            let name = Path::new(subdir).join(entry.file_name());
            files.push((name, output_stamp(&entry.path())?));
        }
    }
    files.sort_unstable_by(|a, b| a.0.cmp(&b.0));
    Ok(files)
}

fn output_stamp(path: &Path) -> io::Result<FileStamp> {
    let meta = path.symlink_metadata()?;
    if !meta.is_file() {
        return Err(invalid_output(path));
    }
    FileStamp::of(&meta)
}

fn invalid_output(path: &Path) -> io::Error {
    io::Error::new(
        io::ErrorKind::InvalidData,
        format!("invalid resource cache output {}", path.display()),
    )
}
