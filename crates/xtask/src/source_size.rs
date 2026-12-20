use std::path::{Path, PathBuf};

use crate::quality_rules;

fn visit(dir: &Path, files: &mut Vec<PathBuf>) -> Result<(), String> {
    let entries =
        std::fs::read_dir(dir).map_err(|e| format!("cannot enumerate {}: {e}", dir.display()))?;
    for entry in entries {
        let entry = entry.map_err(|e| format!("cannot enumerate {}: {e}", dir.display()))?;
        let path = entry.path();
        let kind = entry
            .file_type()
            .map_err(|e| format!("cannot inspect {}: {e}", path.display()))?;
        if kind.is_symlink() {
            return Err(format!("symlink in source-size scan: {}", path.display()));
        }
        if kind.is_dir() {
            visit(&path, files)?;
        } else if kind.is_file() && path.extension().is_some_and(|ext| ext == "rs") {
            files.push(path);
        }
    }
    Ok(())
}

pub fn check(root: &Path) -> Result<(), String> {
    let rules = quality_rules::read(root)?;
    let crates = root.join("crates");
    if !crates.is_dir() {
        return Err(format!("missing source scan root {}", crates.display()));
    }
    let mut files = Vec::new();
    visit(&crates, &mut files)?;
    if files.is_empty() {
        return Err("source-size found no Rust sources; scan is incomplete".into());
    }
    files.sort();
    let mut hard = Vec::new();
    for file in files {
        let content = std::fs::read_to_string(&file)
            .map_err(|e| format!("cannot read {}: {e}", file.display()))?;
        let count = content.lines().count();
        let path = file.strip_prefix(root).unwrap_or(&file).display();
        if count > rules.source_size.hard {
            hard.push(format!(
                "{path}: {count} lines (maximum {})",
                rules.source_size.hard
            ));
        } else if count > rules.source_size.warn {
            eprintln!(
                "warning: {path}: {count} lines (recommended maximum {})",
                rules.source_size.warn
            );
        }
    }
    if hard.is_empty() {
        Ok(())
    } else {
        Err(format!(
            "source-size hard limit exceeded:\n{}",
            hard.join("\n")
        ))
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn line_count_includes_an_unterminated_final_line() {
        let count = |value: &str| value.lines().count();
        assert_eq!(count(""), 0);
        assert_eq!(count("a\n"), 1);
        assert_eq!(count("a\nb"), 2);
    }
}

#[cfg(test)]
mod fixture_tests {
    use super::*;
    use crate::scratch::Directory;

    const RULES: &str = "[complexity]\nallow = [\"clippy::all\"]\ndeny = [\"clippy::too_many_lines\"]\n[source_size]\nwarn = 2\nhard = 3\n[shards]\nmax_count = 256\n[formatting]\ncommand_line_budget = 30000\n[layers]\ncpu = [\"foundation\"]\nforbidden_prefixes = [\"wgpu\"]\nforbidden_names = [\"x\"]\n[layers.packages]\n\"a\" = \"foundation\"\n[layers.allowed]\nfoundation = [\"foundation\"]\n[[boundaries]]\npackage = \"p\"\nadapter = \"unity\"\nfeature = \"unity\"\nforeign_package = \"f\"\nforeign_crate = \"f\"\nfeature_users = [\"u\"]\n[explicit]\nfile = \".hn/explicit.toml\"\n";

    #[test]
    fn configured_line_limit_is_enforced_and_empty_scans_fail() {
        let dir = Directory::new("source-size-test").unwrap();
        dir.write(".hn/quality-rules.toml", RULES).unwrap();
        dir.write("crates/sample/src/lib.rs", &["line"; 3].join("\n"))
            .unwrap();
        check(dir.path()).unwrap();
        dir.write("crates/sample/src/lib.rs", &["line"; 4].join("\n"))
            .unwrap();
        assert!(
            check(dir.path())
                .unwrap_err()
                .contains("4 lines (maximum 3)")
        );
        let empty = Directory::new("source-size-empty").unwrap();
        empty.write(".hn/quality-rules.toml", RULES).unwrap();
        std::fs::create_dir(empty.path().join("crates")).unwrap();
        assert!(check(empty.path()).unwrap_err().contains("no Rust sources"));
    }
}
