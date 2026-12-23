//! The manifest is the contract: every exported symbol is listed with the
//! version that introduced it, and the generated C# bindings expose exactly
//! the same surface. These tests fail the build when any of the three drift.

use std::collections::BTreeSet;
use std::path::Path;

/// Every Rust source under `src/`, so exports in new files are covered without a list here.
fn sources(directory: &Path, found: &mut Vec<String>) {
    for entry in std::fs::read_dir(directory).expect("read source directory") {
        let path = entry.expect("source entry").path();
        if path.is_dir() {
            sources(&path, found);
        } else if path.extension().is_some_and(|ext| ext == "rs") {
            found.push(std::fs::read_to_string(&path).expect("read source"));
        }
    }
}

/// Exports declared anywhere in the crate's sources.
fn declared_exports() -> BTreeSet<String> {
    let mut files = Vec::new();
    sources(
        &Path::new(env!("CARGO_MANIFEST_DIR")).join("src"),
        &mut files,
    );
    let mut names = BTreeSet::new();
    for line in files.iter().flat_map(|file| file.lines()) {
        let line = line.trim();
        if let Some(rest) = line
            .strip_prefix("pub unsafe extern \"C\" fn ")
            .or_else(|| line.strip_prefix("pub extern \"C\" fn "))
        {
            let name = rest.split('(').next().unwrap_or_default().trim().to_owned();
            assert!(!name.is_empty(), "unparsed export line: {line}");
            names.insert(name);
        }
    }
    assert!(!names.is_empty(), "no exports found; parser is stale");
    names
}

fn manifest() -> serde_json::Value {
    let text = std::fs::read_to_string(
        Path::new(env!("CARGO_MANIFEST_DIR")).join("disunity_interface.json"),
    )
    .expect("disunity_interface.json is tracked beside the crate");
    serde_json::from_str(&text).expect("manifest parses as JSON")
}

/// The `NativeBindings.g.cs` and `NativeBindings.<n>.g.cs` parts in `directory`, by name,
/// with their bytes.
fn binding_parts(directory: &Path) -> Vec<(String, Vec<u8>)> {
    let mut parts: Vec<_> = std::fs::read_dir(directory)
        .expect("binding directory")
        .map(|entry| entry.expect("binding entry").path())
        .filter_map(|path| {
            let name = path.file_name()?.to_str()?.to_owned();
            let part = name
                .strip_prefix("NativeBindings.")?
                .strip_suffix("g.cs")?
                .strip_suffix('.')
                .is_none_or(|number| number.bytes().all(|b| b.is_ascii_digit()));
            part.then(|| (name.clone(), std::fs::read(&path).expect("binding part")))
        })
        .collect();
    parts.sort();
    parts
}

/// The `NativeRecords.g.cs` and `NativeRecords.<n>.g.cs` parts in `directory`, by name, with their bytes.
fn record_parts(directory: &Path) -> Vec<(String, Vec<u8>)> {
    let mut parts: Vec<_> = std::fs::read_dir(directory)
        .expect("record directory")
        .map(|entry| entry.expect("record entry").path())
        .filter_map(|path| {
            let name = path.file_name()?.to_str()?.to_owned();
            let part = name
                .strip_prefix("NativeRecords.")?
                .strip_suffix("g.cs")?
                .strip_suffix('.')
                .is_none_or(|number| number.bytes().all(|b| b.is_ascii_digit()));
            part.then(|| (name.clone(), std::fs::read(&path).expect("record part")))
        })
        .collect();
    parts.sort();
    parts
}

fn checked_parts() -> Vec<(String, Vec<u8>)> {
    binding_parts(&Path::new(env!("CARGO_MANIFEST_DIR")).join("../../csharp/Disunity"))
}

/// Every checked import declaration, across all parts of the partial class.
fn generated_bindings() -> String {
    checked_parts()
        .into_iter()
        .map(|(_, bytes)| String::from_utf8(bytes).expect("UTF-8 bindings"))
        .collect()
}

#[test]
fn every_export_is_listed_in_the_manifest() {
    let listed: BTreeSet<String> = manifest()["functions"]
        .as_array()
        .expect("functions is an array")
        .iter()
        .map(|entry| entry["name"].as_str().expect("name").to_owned())
        .collect();
    let declared = declared_exports();
    let missing: Vec<_> = declared.difference(&listed).collect();
    let extra: Vec<_> = listed.difference(&declared).collect();
    assert!(
        missing.is_empty() && extra.is_empty(),
        "manifest drift: missing {missing:?}, extra {extra:?}"
    );
}

#[test]
fn every_manifest_entry_records_since_and_result() {
    for entry in manifest()["functions"]
        .as_array()
        .expect("functions is an array")
    {
        let since = entry["since"].as_str().unwrap_or_default();
        assert!(
            since.matches('.').count() == 2 && !since.is_empty(),
            "since must be a full version, got {since:?}"
        );
        assert_eq!(
            entry["rets"].as_str(),
            Some("DisunityResult"),
            "every export returns DisunityResult"
        );
    }
}

#[test]
fn checked_bindings_match_complete_generated_signatures_and_layouts() {
    let generated = binding_parts(Path::new(env!("OUT_DIR")));
    let names = |parts: &[(String, Vec<u8>)]| {
        parts
            .iter()
            .map(|(name, _)| name.clone())
            .collect::<Vec<_>>()
    };
    assert!(
        !generated.is_empty(),
        "the build generates bindings in OUT_DIR"
    );
    assert_eq!(
        names(&checked_parts()),
        names(&generated),
        "checked binding parts differ from the generated parts"
    );
    assert!(
        checked_parts() == generated,
        "checked csharp/Disunity/NativeBindings*.g.cs differ from the generated imports"
    );
}

#[test]
fn checked_managed_records_match_the_complete_generated_records() {
    let generated = record_parts(Path::new(env!("OUT_DIR")));
    let checked =
        record_parts(&Path::new(env!("CARGO_MANIFEST_DIR")).join("../../csharp/Disunity"));
    assert!(!generated.is_empty(), "the build generates managed records");
    assert_eq!(
        checked, generated,
        "complete generated record declarations drifted"
    );
}

#[test]
fn generated_records_cover_every_layout_in_the_abi_surface() {
    let declarations = record_parts(Path::new(env!("OUT_DIR")))
        .into_iter()
        .map(|(_, bytes)| String::from_utf8(bytes).expect("generated C# is UTF-8"))
        .collect::<String>();
    let records: BTreeSet<_> = declarations
        .lines()
        .filter_map(|line| line.split_once(" struct "))
        .filter_map(|(_, rest)| rest.split_whitespace().next())
        .collect();
    for name in include_str!("../abi/surface.g.txt")
        .lines()
        .filter_map(|line| line.strip_prefix("record "))
        .filter_map(|record| record.split_once(':'))
        .map(|(name, _)| name)
    {
        assert!(records.contains(name), "missing generated record {name}");
    }
}

#[test]
fn checked_bindings_import_every_export() {
    let bindings = generated_bindings();
    let imported: BTreeSet<String> = bindings
        .split("EntryPoint = \"")
        .skip(1)
        .map(|rest| rest.split('"').next().unwrap_or_default().to_owned())
        .collect();
    let declared = declared_exports();
    let missing: Vec<_> = declared.difference(&imported).collect();
    let extra: Vec<_> = imported.difference(&declared).collect();
    assert!(
        missing.is_empty() && extra.is_empty(),
        "bindings drift (list new ABI files in build.rs EXTERN_INPUTS): missing {missing:?}, extra {extra:?}"
    );
}
