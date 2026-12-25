//! The serialized files of a player's data directory, opened on first use, and the
//! references between them.

use std::{
    collections::{BTreeMap, btree_map::Entry},
    path::{Path, PathBuf},
    sync::Arc,
};

use worldrunner_unity_serialized::{SerializedFile, classes::MonoScript, object::PPtr};

use crate::{PlayerError, player_objects::OpenFile};

/// The directory of a player's data directory that holds the engine's built-in resource files.
const BUILT_IN_DIR: &str = "Resources";

/// A script class as a `MonoScript` names it.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct ScriptClass {
    /// The assembly's name without `.dll`, such as `Assembly-CSharp`.
    pub assembly: String,
    /// The namespace and class name, joined by a dot.
    pub full_name: String,
    /// The script's execution order: scripts with a lower order run first.
    pub execution_order: i32,
}

impl ScriptClass {
    /// The class's key in the script layouts: `Assembly:Namespace.Class`.
    #[must_use]
    pub fn key(&self) -> String {
        format!("{}:{}", self.assembly, self.full_name)
    }
}

/// Where the external file `name` lives: beside the player's serialized files, or in the
/// `Resources` directory, where a player keeps the engine's built-in resource files that
/// references name as `Resources/unity_builtin_extra` and `Library/unity default resources`.
/// A name found in neither stays beside the other files, where opening it reports the miss.
fn external_path(data_dir: &Path, name: &str) -> PathBuf {
    let beside = data_dir.join(name);
    if beside.is_file() {
        return beside;
    }
    let built_in = data_dir.join(BUILT_IN_DIR).join(name);
    if built_in.is_file() { built_in } else { beside }
}

/// The path of the file a reference points into, by its external's name in the data directory.
/// The name is the last path segment of the external's path, refused when empty, a dot or
/// dot-dot, or when it carries a drive colon.
fn referenced_path(
    data_dir: &Path,
    externals: &[worldrunner_unity_serialized::External],
    path: &Path,
    pptr: PPtr,
) -> Result<PathBuf, PlayerError> {
    if pptr.file_id == 0 {
        return Ok(path.to_owned());
    }
    let unresolved = || PlayerError::UnresolvedReference {
        path: path.to_owned(),
        file_id: pptr.file_id,
        path_id: pptr.path_id,
    };
    let index = pptr
        .file_id
        .checked_sub(1)
        .and_then(|id| usize::try_from(id).ok());
    let external = index
        .and_then(|i| externals.get(i))
        .ok_or_else(unresolved)?;
    let name = external
        .path
        .rsplit(['/', '\\'])
        .next()
        .unwrap_or(&external.path);
    if matches!(name, "" | "." | "..") || name.contains(':') {
        return Err(unresolved());
    }
    Ok(external_path(data_dir, name))
}

/// A per-thread view of the player's files for a decode worker: metadata shared by
/// reference from the admitter's cache, one open handle per path on this thread, and
/// script classes the worker resolves itself.
pub(crate) struct WorkerFiles {
    pub(crate) data_dir: PathBuf,
    /// File metadata shared with the other decode workers, read once per path.
    metadata: Arc<std::sync::Mutex<BTreeMap<PathBuf, Arc<SerializedFile>>>>,
    open: BTreeMap<PathBuf, OpenFile>,
    scripts: BTreeMap<(PathBuf, i64), ScriptClass>,
    pub(crate) io: Option<crate::plan_io::PlanIo>,
}

impl WorkerFiles {
    pub(crate) fn with_metadata(
        data_dir: &Path,
        io: Option<&crate::plan_io::PlanIo>,
        metadata: Arc<std::sync::Mutex<BTreeMap<PathBuf, Arc<SerializedFile>>>>,
    ) -> Self {
        Self {
            data_dir: data_dir.to_owned(),
            metadata,
            open: BTreeMap::new(),
            scripts: BTreeMap::new(),
            io: io.cloned(),
        }
    }

    pub(crate) fn open_path(&mut self, path: &Path) -> Result<&mut OpenFile, PlayerError> {
        match self.open.entry(path.to_owned()) {
            Entry::Occupied(entry) => Ok(entry.into_mut()),
            Entry::Vacant(entry) => {
                let cached = lock_metadata(&self.metadata).get(path).cloned();
                let (file, fresh) = OpenFile::open_with_metadata(path, cached, self.io.clone())?;
                if let Some(fresh) = fresh {
                    lock_metadata(&self.metadata)
                        .entry(path.to_owned())
                        .or_insert(fresh);
                }
                Ok(entry.insert(file))
            }
        }
    }

    pub(crate) fn script_class(
        &mut self,
        path: &Path,
        script: PPtr,
    ) -> Result<ScriptClass, PlayerError> {
        let target = self.referenced_file(path, script)?;
        let key = (target.clone(), script.path_id);
        if let Some(class) = self.scripts.get(&key) {
            return Ok(class.clone());
        }
        let script: MonoScript = self.open_path(&target)?.decode(script.path_id)?;
        let full_name = if script.namespace.is_empty() {
            script.class_name
        } else {
            format!("{}.{}", script.namespace, script.class_name)
        };
        let assembly = script
            .assembly
            .strip_suffix(".dll")
            .unwrap_or(&script.assembly)
            .to_owned();
        let class = ScriptClass {
            assembly,
            full_name,
            execution_order: script.execution_order,
        };
        self.scripts.insert(key, class.clone());
        Ok(class)
    }

    /// The path of the file a reference points into: this file, or an external file by its
    /// name in the data directory.
    pub(crate) fn referenced_file(
        &mut self,
        path: &Path,
        pptr: PPtr,
    ) -> Result<PathBuf, PlayerError> {
        if pptr.file_id == 0 {
            return Ok(path.to_owned());
        }
        let externals = {
            let open = self.open_path(path)?;
            open.file.externals.clone()
        };
        referenced_path(&self.data_dir, &externals, path, pptr)
    }
}

pub(crate) struct PlayerFiles {
    pub(crate) data_dir: PathBuf,
    open: BTreeMap<PathBuf, OpenFile>,
    scripts: BTreeMap<(PathBuf, i64), ScriptClass>,
    pub(crate) io: Option<crate::plan_io::PlanIo>,
}

impl PlayerFiles {
    pub(crate) fn new(data_dir: &Path) -> Self {
        Self::with_io(data_dir, None)
    }

    pub(crate) fn with_io(data_dir: &Path, io: Option<&crate::plan_io::PlanIo>) -> Self {
        Self {
            io: io.cloned(),
            data_dir: data_dir.to_owned(),
            open: BTreeMap::new(),
            scripts: BTreeMap::new(),
        }
    }

    pub(crate) fn open_path(&mut self, path: &Path) -> Result<&mut OpenFile, PlayerError> {
        match self.open.entry(path.to_owned()) {
            Entry::Occupied(entry) => Ok(entry.into_mut()),
            Entry::Vacant(entry) => {
                Ok(entry.insert(OpenFile::open_with_io(path, self.io.clone())?))
            }
        }
    }

    /// The open file a same-file reference points into.
    pub(crate) fn local(&mut self, path: &Path, pptr: PPtr) -> Result<&mut OpenFile, PlayerError> {
        if pptr.file_id != 0 {
            return Err(PlayerError::UnresolvedReference {
                path: path.to_owned(),
                file_id: pptr.file_id,
                path_id: pptr.path_id,
            });
        }
        self.open_path(path)
    }

    /// The class of the script a reference from `path` points to.
    pub(crate) fn script_class(
        &mut self,
        path: &Path,
        script: PPtr,
    ) -> Result<ScriptClass, PlayerError> {
        let target = self.referenced_file(path, script)?;
        let key = (target.clone(), script.path_id);
        if let Some(class) = self.scripts.get(&key) {
            return Ok(class.clone());
        }
        let script: MonoScript = self.open_path(&target)?.decode(script.path_id)?;
        let full_name = if script.namespace.is_empty() {
            script.class_name
        } else {
            format!("{}.{}", script.namespace, script.class_name)
        };
        let assembly = script
            .assembly
            .strip_suffix(".dll")
            .unwrap_or(&script.assembly)
            .to_owned();
        let class = ScriptClass {
            assembly,
            full_name,
            execution_order: script.execution_order,
        };
        self.scripts.insert(key, class.clone());
        Ok(class)
    }

    /// The path of the file a reference points into: this file, or an external file by its
    /// name in the data directory.
    pub(crate) fn referenced_file(
        &mut self,
        path: &Path,
        pptr: PPtr,
    ) -> Result<PathBuf, PlayerError> {
        if pptr.file_id == 0 {
            return Ok(path.to_owned());
        }
        let externals = {
            let open = self.open_path(path)?;
            open.file.externals.clone()
        };
        referenced_path(&self.data_dir, &externals, path, pptr)
    }

    /// The serialized size of the object at `path`/`path_id`, from the shared
    /// metadata cache, without reading object data. Returns 0 when the file
    /// cannot be opened or the object is unknown, which only relaxes the
    /// decode-ahead byte budget. Used to size a prefetch before submitting it,
    /// so the pool never holds decoded bytes far ahead of the admitter.
    pub(crate) fn object_size(&mut self, path: &Path, path_id: i64) -> u64 {
        let file = match self.open_path(path) {
            Ok(open) => open.file.clone(),
            Err(_) => return 0,
        };
        file.object(path_id)
            .map_or(0, |object| u64::from(object.size))
    }
}

fn lock_metadata(
    metadata: &std::sync::Mutex<BTreeMap<PathBuf, Arc<SerializedFile>>>,
) -> std::sync::MutexGuard<'_, BTreeMap<PathBuf, Arc<SerializedFile>>> {
    // Each cache update inserts one complete metadata entry, so poison cannot corrupt entries.
    metadata
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}
