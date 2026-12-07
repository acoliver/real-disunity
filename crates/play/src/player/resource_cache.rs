//! Complete, immutable resource generations. Only the publisher uses the staging directory.
mod identity;

use std::{
    fs::{self, File, OpenOptions},
    io,
    path::{Path, PathBuf},
    time::Instant,
};

use serde::{Deserialize, Serialize};

use crate::PlayError;
pub(super) use identity::{BuildIdentity, Input};
use identity::{FileStamp, inventory};

pub(super) const CATALOG: &str = "resources.json";
const MANIFEST: &str = "complete.json";

// Bump when importer changes alter planned resources, dependencies or diagnostics.
pub(super) const IMPORTER_REVISION: u32 = 1;

#[derive(Deserialize, Serialize)]
pub(super) struct Summary {
    pub(super) entries: usize,
    pub(super) assets: usize,
    pub(super) differences: Vec<String>,
}

pub(super) struct Catalog {
    pub(super) path: PathBuf,
    pub(super) summary: Summary,
    pub(super) hit: bool,
}

#[derive(Deserialize, Serialize)]
struct Manifest {
    key: String,
    summary: Summary,
    files: Vec<(PathBuf, FileStamp)>,
}

pub(super) fn reuse(
    cache: &Path,
    input: &Input<'_>,
    plan: impl FnOnce(&Path) -> Result<Summary, PlayError>,
) -> Result<Catalog, PlayError> {
    let started = Instant::now();
    let key = input.key().map_err(io_error(input.data))?;
    let generation = cache.join(&key);
    let existing = load_generation(&generation, &key);
    crate::startup::report("resource_cache_lookup", started.elapsed());
    if let Some(catalog) = existing {
        return Ok(catalog);
    }

    let _lock = lock(cache).map_err(io_error(cache))?;
    if input.key().map_err(io_error(input.data))? != key {
        return Err(changed_input(input.data));
    }
    if let Some(catalog) = load_generation(&generation, &key) {
        return Ok(catalog);
    }

    let stage = cache.join(format!(".{key}.building"));
    remove(&stage)
        .and_then(|()| fs::create_dir(&stage))
        .map_err(io_error(&stage))?;
    let result = build(cache, &stage, &generation, &key, input, plan);
    if result.is_err() {
        let _ = remove(&stage);
    }
    result
}

fn load_generation(directory: &Path, key: &str) -> Option<Catalog> {
    if !directory.symlink_metadata().ok()?.is_dir() {
        return None;
    }
    let manifest: Manifest =
        serde_json::from_slice(&fs::read(directory.join(MANIFEST)).ok()?).ok()?;
    if manifest.key != key || manifest.files != inventory(directory).ok()? {
        return None;
    }
    Some(Catalog {
        path: directory.join(CATALOG),
        summary: manifest.summary,
        hit: true,
    })
}

fn build(
    cache: &Path,
    stage: &Path,
    generation: &Path,
    key: &str,
    input: &Input<'_>,
    plan: impl FnOnce(&Path) -> Result<Summary, PlayError>,
) -> Result<Catalog, PlayError> {
    let summary = plan(stage)?;
    if input.key().map_err(io_error(input.data))? != key {
        return Err(changed_input(input.data));
    }
    let files = inventory(stage).map_err(io_error(stage))?;
    let manifest = Manifest {
        key: key.to_owned(),
        summary,
        files,
    };
    let manifest_path = stage.join(MANIFEST);
    let bytes = serde_json::to_vec(&manifest).expect("resource cache manifest serializes");
    fs::write(&manifest_path, bytes).map_err(io_error(&manifest_path))?;
    remove(generation)
        .and_then(|()| fs::rename(stage, generation))
        .map_err(io_error(generation))?;
    cleanup_generations(cache, generation).map_err(io_error(cache))?;
    Ok(Catalog {
        path: generation.join(CATALOG),
        summary: manifest.summary,
        hit: false,
    })
}

fn changed_input(path: &Path) -> PlayError {
    PlayError::Invalid(format!(
        "resource inputs in {} changed during planning",
        path.display()
    ))
}

fn lock(cache: &Path) -> io::Result<File> {
    fs::create_dir_all(cache)?;
    let file = OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(cache.join(".publish.lock"))?;
    file.lock()?;
    Ok(file)
}

fn remove(path: &Path) -> io::Result<()> {
    match path.symlink_metadata() {
        Ok(meta) if meta.is_dir() => fs::remove_dir_all(path),
        Ok(_) => fs::remove_file(path),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(error),
    }
}

fn cleanup_generations(cache: &Path, current: &Path) -> io::Result<()> {
    let root = cache.canonicalize()?;
    let name = current
        .file_name()
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "generation has no name"))?;
    let current_parent = current
        .parent()
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "generation has no parent"))?;
    if current_parent.canonicalize()? != root || root.join(name) == root {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "generation is not a direct cache child",
        ));
    }
    let keep = root.join(name);
    for entry in fs::read_dir(&root)? {
        let path = entry?.path();
        if path == keep
            || path
                .file_name()
                .is_some_and(|entry| entry == ".publish.lock")
        {
            continue;
        }
        if path.parent() != Some(root.as_path()) || path == root {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "cache entry is not a direct child",
            ));
        }
        remove(&path)?;
    }
    Ok(())
}

fn io_error(path: &Path) -> impl FnOnce(io::Error) -> PlayError {
    |error| PlayError::Io(path.to_owned(), error)
}

#[cfg(test)]
mod tests;
