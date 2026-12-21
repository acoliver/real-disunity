//! Script components of a player's serialized files, decoded with script layouts.

use std::{collections::BTreeMap, path::Path, sync::Arc};

use worldrunner_unity_serialized::{
    ClassId,
    classes::MonoBehaviour,
    object::decode,
    script_data::{ScriptFields, ScriptLayouts, read_script, read_script_borrowed},
};

use crate::{
    PlayerError,
    player_files::{PlayerFiles, ScriptClass, WorkerFiles},
};

/// How many failures of each cause [`script_census`] keeps as examples.
const EXAMPLES_KEPT: usize = 3;

/// Counts of a player's `MonoBehaviour` objects whose script fields decode.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ScriptCensus {
    pub objects: usize,
    pub decoded: usize,
    /// Decoded components with no script, such as assets whose script the build stripped.
    /// They have no script data.
    pub missing_scripts: usize,
    /// Failures by script class (or by cause, when the class is unknown): a count and the
    /// first errors, each naming its file and path ID.
    pub failures: BTreeMap<String, (usize, Vec<String>)>,
}

/// Decodes the script fields of every `MonoBehaviour` in the named files of a data directory.
///
/// # Errors
/// Fails when a file cannot be read or an object's header does not decode; script data that
/// does not decode is counted.
pub fn script_census(
    data_dir: &Path,
    files: &[String],
    layouts: &ScriptLayouts,
) -> Result<ScriptCensus, PlayerError> {
    let mut census = ScriptCensus::default();
    let mut player = PlayerFiles::new(data_dir);
    for name in files {
        let path = data_dir.join(name);
        let ids: Vec<i64> = player
            .open_path(&path)?
            .file
            .objects()
            .iter()
            .filter(|o| o.class_id == ClassId::MONO_BEHAVIOUR)
            .map(|o| o.path_id)
            .collect();
        for path_id in ids {
            census.objects += 1;
            match script_fields(&mut player, &path, path_id, layouts)? {
                Ok(data) => {
                    census.decoded += 1;
                    census.missing_scripts += usize::from(data.class.is_none());
                }
                Err((group, error)) => {
                    let entry = census.failures.entry(group).or_default();
                    entry.0 += 1;
                    if entry.1.len() < EXAMPLES_KEPT {
                        entry.1.push(format!("{name}:{path_id}: {error}"));
                    }
                }
            }
        }
    }
    Ok(census)
}

/// Why a script component's fields do not decode: a group (the script class key, or the
/// cause when there is no class) and the error.
pub(crate) type ScriptFailure = (String, String);

/// A script component's class and decoded fields. A component without a script has no
/// class and no fields.
#[derive(Clone, Debug, PartialEq)]
pub struct ScriptData<'layout> {
    pub class: Option<ScriptClass>,
    /// The object's name: an asset's name, empty for most components.
    pub name: String,
    pub enabled: bool,
    pub fields: ScriptFields<&'layout str>,
}

/// The owned form of [`ScriptData`]: field names shared, so it can cross threads.
/// Each layout field's name is allocated once per decode and cloned by
/// reference count into every instance of the type.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct OwnedScriptData {
    pub class: Option<ScriptClass>,
    pub name: String,
    pub enabled: bool,
    pub fields: ScriptFields<Arc<str>>,
}

/// A `MonoBehaviour`'s script fields, or why they do not decode.
///
/// # Errors
/// Fails when the file cannot be read or the object's header does not decode.
pub(crate) fn script_fields<'layout>(
    player: &mut PlayerFiles,
    path: &Path,
    path_id: i64,
    layouts: &'layout ScriptLayouts,
) -> Result<Result<ScriptData<'layout>, ScriptFailure>, PlayerError> {
    let open = player.open_path(path)?;
    let object = *open
        .file
        .object(path_id)
        .ok_or_else(|| PlayerError::MissingObject {
            path: path.to_owned(),
            path_id,
        })?;
    let bytes = open.bytes(&object)?;
    let big_endian = open.file.header.big_endian;
    let behaviour: MonoBehaviour =
        decode(&bytes, &object, big_endian).map_err(|source| open.error(source))?;
    if behaviour.script.is_null() {
        let size = behaviour.script_data.len();
        return Ok(if size == 0 {
            Ok(ScriptData {
                class: None,
                name: behaviour.name,
                enabled: behaviour.enabled,
                fields: Vec::new(),
            })
        } else {
            Err((
                "no script".to_owned(),
                format!("{size} bytes of script data"),
            ))
        });
    }
    let class = match player.script_class(path, behaviour.script) {
        Ok(class) => class,
        Err(error) => return Ok(Err(("script reference".to_owned(), error.to_string()))),
    };
    let Some(root) = layouts.find(&class.key()) else {
        return Ok(Err((class.key(), "no layout".to_owned())));
    };
    let fields = read_script_borrowed(
        &bytes,
        behaviour.script_data.start,
        big_endian,
        layouts,
        root,
    );
    Ok(match fields {
        Ok(fields) => Ok(ScriptData {
            class: Some(class),
            name: behaviour.name,
            enabled: behaviour.enabled,
            fields,
        }),
        Err(error) => Err((class.key(), error.to_string())),
    })
}

/// Decodes a script asset's fields on a worker thread, owning every name so the result
/// can be handed to the admitter. Uses the owned `read_script`, which shares one
/// `Arc<str>` per layout field between all instances, rather than borrowing
/// from the worker's layouts copy.
///
/// # Errors
/// Fails when the file cannot be read or the object's header does not decode.
pub(crate) fn decode_script_asset_owned(
    player: &mut WorkerFiles,
    path: &Path,
    path_id: i64,
    layouts: &ScriptLayouts,
    scratch: &mut Vec<u8>,
) -> Result<Result<OwnedScriptData, ScriptFailure>, PlayerError> {
    let open = player.open_path(path)?;
    let object = *open
        .file
        .object(path_id)
        .ok_or_else(|| PlayerError::MissingObject {
            path: path.to_owned(),
            path_id,
        })?;
    open.bytes_into(&object, scratch)?;
    let bytes = scratch.as_slice();
    let big_endian = open.file.header.big_endian;
    let behaviour: MonoBehaviour = open
        .measure_decode(|| decode(bytes, &object, big_endian))
        .map_err(|source| open.error(source))?;
    // The behaviour header is decoded; `bytes` is reborrowed below only
    // for the field read, which owns its strings, so the scratch stays
    // the single source copy for this decode.
    if behaviour.script.is_null() {
        let size = behaviour.script_data.len();
        return Ok(if size == 0 {
            Ok(OwnedScriptData {
                class: None,
                name: behaviour.name,
                enabled: behaviour.enabled,
                fields: Vec::new(),
            })
        } else {
            Err((
                "no script".to_owned(),
                format!("{size} bytes of script data"),
            ))
        });
    }
    let class = match player.script_class(path, behaviour.script) {
        Ok(class) => class,
        Err(error) => return Ok(Err(("script reference".to_owned(), error.to_string()))),
    };
    let Some(root) = layouts.find(&class.key()) else {
        return Ok(Err((class.key(), "no layout".to_owned())));
    };
    let fields = read_script(
        bytes,
        behaviour.script_data.start,
        big_endian,
        layouts,
        root,
    );
    Ok(match fields {
        Ok(fields) => Ok(OwnedScriptData {
            class: Some(class),
            name: behaviour.name,
            enabled: behaviour.enabled,
            fields,
        }),
        Err(error) => Err((class.key(), error.to_string())),
    })
}

/// What a `MonoBehaviour` object is to a reference that names it.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Referenced {
    /// A script asset (a `ScriptableObject`) whose fields decode.
    Asset,
    /// A component of a game object, which a resource cannot hold.
    Component,
    /// A script asset whose fields do not decode, with the script and the reason.
    Unreadable(String),
}

/// Whether the `MonoBehaviour` at `path_id` of `path` is a script asset a plan can hold.
///
/// # Errors
/// Fails when the file cannot be read or the object's header does not decode.
pub(crate) fn referenced_script(
    player: &mut PlayerFiles,
    path: &Path,
    path_id: i64,
    layouts: &ScriptLayouts,
) -> Result<Referenced, PlayerError> {
    let open = player.open_path(path)?;
    let object = *open
        .file
        .object(path_id)
        .ok_or_else(|| PlayerError::MissingObject {
            path: path.to_owned(),
            path_id,
        })?;
    let bytes = open.bytes(&object)?;
    let big_endian = open.file.header.big_endian;
    let behaviour: MonoBehaviour =
        decode(&bytes, &object, big_endian).map_err(|source| open.error(source))?;
    if !behaviour.game_object.is_null() {
        return Ok(Referenced::Component);
    }
    Ok(match script_fields(player, path, path_id, layouts)? {
        Ok(_) => Referenced::Asset,
        Err((script, reason)) => Referenced::Unreadable(format!("{script}: {reason}")),
    })
}
