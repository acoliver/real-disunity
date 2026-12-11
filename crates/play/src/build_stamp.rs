//! Skips a managed `dotnet build` whose inputs are unchanged since it last succeeded. A no-op
//! `dotnet build` still evaluates and restores the projects, which costs seconds on every launch.

use crate::PlayError;
use std::ffi::OsStr;
use std::path::{Path, PathBuf};

/// The file a successful build leaves in its output directory, holding the inputs' digest.
const STAMP: &str = ".disunity-build-stamp";

/// What a build reads: source trees, single files and the command that builds them.
pub(crate) struct BuildInputs<'a> {
    pub dirs: &'a [PathBuf],
    pub files: &'a [PathBuf],
    pub command: &'a [&'a OsStr],
}

/// A digest of every input file and the command. Build outputs (`bin`, `obj`) and hidden
/// entries inside the source trees are not inputs.
pub(crate) fn digest(inputs: &BuildInputs<'_>) -> Result<String, PlayError> {
    let mut hasher = blake3::Hasher::new();
    for part in inputs.command {
        field(&mut hasher, part.as_encoded_bytes());
    }
    let mut files = Vec::new();
    for dir in inputs.dirs {
        source_files(dir, &mut files)?;
    }
    files.sort();
    files.extend(inputs.files.iter().cloned());
    for file in &files {
        let bytes = std::fs::read(file).map_err(|error| PlayError::Io(file.clone(), error))?;
        field(&mut hasher, file.as_os_str().as_encoded_bytes());
        field(&mut hasher, &bytes);
    }
    Ok(hasher.finalize().to_hex().to_string())
}

/// Hashes one length-prefixed field, so adjacent fields cannot run together.
fn field(hasher: &mut blake3::Hasher, bytes: &[u8]) {
    hasher.update(&(bytes.len() as u64).to_le_bytes());
    hasher.update(bytes);
}

fn source_files(dir: &Path, files: &mut Vec<PathBuf>) -> Result<(), PlayError> {
    let entries = std::fs::read_dir(dir).map_err(|error| PlayError::Io(dir.to_owned(), error))?;
    for entry in entries {
        let entry = entry.map_err(|error| PlayError::Io(dir.to_owned(), error))?;
        let name = entry.file_name();
        if name.as_encoded_bytes().starts_with(b".") || name == "bin" || name == "obj" {
            continue;
        }
        let path = entry.path();
        let kind = entry
            .file_type()
            .map_err(|error| PlayError::Io(path.clone(), error))?;
        if kind.is_dir() {
            source_files(&path, files)?;
        } else {
            files.push(path);
        }
    }
    Ok(())
}

/// Runs `build` unless `output` holds a stamp equal to `digest` and `product` exists. The
/// stamp is removed before building and written only after the build succeeds, so a failed or
/// interrupted build always builds again. Returns whether it built.
pub(crate) fn build_unless_current(
    output: &Path,
    product: &Path,
    digest: &str,
    build: impl FnOnce() -> Result<(), PlayError>,
) -> Result<bool, PlayError> {
    let stamp = output.join(STAMP);
    let current = std::fs::read_to_string(&stamp).is_ok_and(|recorded| recorded == digest);
    if current && product.is_file() {
        return Ok(false);
    }
    match std::fs::remove_file(&stamp) {
        Err(error) if error.kind() != std::io::ErrorKind::NotFound => {
            return Err(PlayError::Io(stamp, error));
        }
        _ => {}
    }
    build()?;
    std::fs::write(&stamp, digest).map_err(|error| PlayError::Io(stamp, error))?;
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;
    use std::fs;

    fn tree() -> tempfile::TempDir {
        let dir = tempfile::tempdir().expect("temporary directory");
        let project = dir.path().join("src/Engine");
        fs::create_dir_all(project.join("bin")).expect("bin");
        fs::create_dir_all(project.join("obj")).expect("obj");
        fs::write(project.join("Engine.csproj"), "<Project />").expect("csproj");
        fs::write(project.join("Behaviour.cs"), "class Behaviour {}").expect("source");
        fs::write(project.join("bin/Engine.dll"), "old").expect("output");
        fs::write(project.join("obj/cache"), "old").expect("intermediate");
        fs::write(dir.path().join("surface.txt"), "fn a()").expect("surface");
        dir
    }

    fn digest_of(root: &Path, command: &[&OsStr]) -> String {
        digest(&BuildInputs {
            dirs: &[root.join("src")],
            files: &[root.join("surface.txt")],
            command,
        })
        .expect("digest")
    }

    const BUILD: [&str; 2] = ["build", "Engine.csproj"];

    fn command() -> Vec<&'static OsStr> {
        BUILD.iter().map(OsStr::new).collect()
    }

    #[test]
    fn digest_follows_sources_and_ignores_build_outputs() {
        let dir = tree();
        let root = dir.path();
        let first = digest_of(root, &command());
        assert_eq!(
            first,
            digest_of(root, &command()),
            "the same inputs give the same digest"
        );
        fs::write(root.join("src/Engine/bin/Engine.dll"), "new").expect("output");
        fs::write(root.join("src/Engine/obj/cache"), "new").expect("intermediate");
        assert_eq!(
            first,
            digest_of(root, &command()),
            "build outputs are not inputs"
        );
        fs::write(root.join("src/Engine/Behaviour.cs"), "class Behaviour { }").expect("edit");
        let edited = digest_of(root, &command());
        assert_ne!(first, edited, "an edited source file changes the digest");
        fs::write(root.join("src/Engine/Extra.cs"), "class Extra {}").expect("add");
        let added = digest_of(root, &command());
        assert_ne!(edited, added, "an added source file changes the digest");
        fs::rename(
            root.join("src/Engine/Extra.cs"),
            root.join("src/Engine/Moved.cs"),
        )
        .expect("rename");
        assert_ne!(
            added,
            digest_of(root, &command()),
            "a renamed source file changes the digest"
        );
    }

    #[test]
    fn digest_follows_single_files_and_the_command() {
        let dir = tree();
        let root = dir.path();
        let first = digest_of(root, &command());
        fs::write(root.join("surface.txt"), "fn a()\nfn b()").expect("surface");
        let surface = digest_of(root, &command());
        assert_ne!(first, surface, "a changed input file changes the digest");
        let release = [OsStr::new("build"), OsStr::new("Other.csproj")];
        assert_ne!(
            surface,
            digest_of(root, &release),
            "a different command changes the digest"
        );
    }

    #[test]
    fn build_runs_once_until_inputs_change() {
        let out = tempfile::tempdir().expect("output");
        let product = out.path().join("Engine.dll");
        let runs = Cell::new(0);
        let build = || {
            runs.set(runs.get() + 1);
            fs::write(&product, "dll").map_err(|e| PlayError::Io(product.clone(), e))
        };
        assert!(build_unless_current(out.path(), &product, "one", build).expect("first"));
        assert!(!build_unless_current(out.path(), &product, "one", build).expect("second"));
        assert_eq!(1, runs.get(), "unchanged inputs skip the build");
        assert!(build_unless_current(out.path(), &product, "two", build).expect("changed"));
        assert_eq!(2, runs.get(), "changed inputs build again");
        fs::remove_file(&product).expect("remove product");
        assert!(build_unless_current(out.path(), &product, "two", build).expect("missing"));
        assert_eq!(3, runs.get(), "a missing product builds again");
    }

    #[test]
    fn failed_build_builds_again() {
        let out = tempfile::tempdir().expect("output");
        let product = out.path().join("Engine.dll");
        fs::write(&product, "dll").expect("product");
        let built = build_unless_current(out.path(), &product, "one", || Ok(()));
        assert!(built.expect("first build"));
        let failed = build_unless_current(out.path(), &product, "two", || {
            Err(PlayError::Invalid("compile error".into()))
        });
        assert!(failed.is_err(), "the build error is returned");
        let runs = Cell::new(0);
        let again = build_unless_current(out.path(), &product, "one", || {
            runs.set(runs.get() + 1);
            Ok(())
        });
        assert!(
            again.expect("rebuild"),
            "a stamp from before a failed build does not count"
        );
        assert_eq!(1, runs.get());
    }
}
