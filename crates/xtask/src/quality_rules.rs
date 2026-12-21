use std::collections::BTreeMap;
use std::path::Path;

use serde::Deserialize;

pub const FILE: &str = ".hn/quality-rules.toml";

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Rules {
    pub complexity: Complexity,
    pub source_size: SourceSize,
    pub shards: Shards,
    pub formatting: Formatting,
    pub layers: Layers,
    pub boundaries: Vec<Boundary>,
    pub explicit: Explicit,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Complexity {
    pub allow: Vec<String>,
    pub deny: Vec<String>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SourceSize {
    pub warn: usize,
    pub hard: usize,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Shards {
    pub max_count: usize,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Formatting {
    pub command_line_budget: usize,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Layers {
    pub cpu: Vec<String>,
    pub packages: BTreeMap<String, String>,
    pub allowed: BTreeMap<String, Vec<String>>,
    pub forbidden_prefixes: Vec<String>,
    pub forbidden_names: Vec<String>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Boundary {
    pub package: String,
    pub adapter: String,
    pub feature: String,
    pub foreign_package: String,
    pub foreign_crate: String,
    pub feature_users: Vec<String>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Explicit {
    pub file: String,
}

pub fn read(root: &Path) -> Result<Rules, String> {
    let path = root.join(FILE);
    let text = std::fs::read_to_string(&path)
        .map_err(|error| format!("cannot read {}: {error}", path.display()))?;
    let rules: Rules =
        toml::from_str(&text).map_err(|error| format!("invalid {}: {error}", path.display()))?;
    if rules.source_size.warn == 0
        || rules.source_size.hard < rules.source_size.warn
        || rules.shards.max_count == 0
        || rules.complexity.deny.is_empty()
        || rules.formatting.command_line_budget == 0
        || rules.layers.cpu.is_empty()
        || rules.layers.packages.is_empty()
        || rules.layers.allowed.is_empty()
        || rules.layers.forbidden_prefixes.is_empty()
        || rules.layers.forbidden_names.is_empty()
        || rules.boundaries.is_empty()
        || rules.explicit.file.trim().is_empty()
    {
        return Err(format!("invalid values in {}", path.display()));
    }
    Ok(rules)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::scratch::Directory;

    const LAYERS: &str = r#"
[layers]
cpu = ["foundation", "world", "bridge"]
packages = { "worldrunner-asset-id" = "foundation" }
allowed = { foundation = ["foundation"], world = ["foundation", "world"] }
forbidden_prefixes = ["wgpu"]
forbidden_names = ["worldrunner-render-gpu"]
"#;

    const BOUNDARIES: &str = r#"
[[boundaries]]
package = "worldrunner-render-program"
adapter = "unity"
feature = "unity"
foreign_package = "worldrunner-unity-serialized"
foreign_crate = "worldrunner_unity_serialized"
feature_users = ["worldrunner-play", "worldrunner-unity-import"]
"#;

    const EXPLICIT: &str = r#"
[explicit]
file = ".hn/explicit.toml"
"#;

    #[test]
    fn rules_file_controls_lint_list_size_limit_and_shard_limit() {
        let dir = Directory::new("quality-rules-test").unwrap();
        dir.write(
            FILE,
            &format!(
                "[complexity]\nallow = [\"clippy::all\"]\ndeny = [\"clippy::needless_pass_by_value\"]\n[source_size]\nwarn = 2\nhard = 3\n[shards]\nmax_count = 4\n[formatting]\ncommand_line_budget = 30000\n{LAYERS}{BOUNDARIES}{EXPLICIT}"
            ),
        )
        .unwrap();
        let rules = read(dir.path()).unwrap();
        assert_eq!(rules.complexity.deny, ["clippy::needless_pass_by_value"]);
        assert_eq!(
            crate::commands::complexity_lint_args(&rules.complexity),
            ["-A", "clippy::all", "-D", "clippy::needless_pass_by_value"]
        );
        assert_eq!(rules.source_size.warn, 2);
        assert_eq!(rules.source_size.hard, 3);
        assert_eq!(rules.shards.max_count, 4);
        assert_eq!(rules.formatting.command_line_budget, 30_000);
        assert_eq!(rules.layers.cpu, ["foundation", "world", "bridge"]);
        assert_eq!(rules.layers.packages["worldrunner-asset-id"], "foundation");
        assert_eq!(rules.layers.allowed["world"], ["foundation", "world"]);
        assert_eq!(rules.layers.forbidden_prefixes, ["wgpu"]);
        assert_eq!(rules.layers.forbidden_names, ["worldrunner-render-gpu"]);
        assert_eq!(rules.boundaries[0].package, "worldrunner-render-program");
        assert_eq!(rules.boundaries[0].feature_users.len(), 2);
        assert_eq!(rules.explicit.file, ".hn/explicit.toml");
    }

    #[test]
    fn missing_and_malformed_rules_fail_loudly() {
        let dir = Directory::new("quality-rules-invalid").unwrap();
        assert!(read(dir.path()).unwrap_err().contains(FILE));
        dir.write(FILE, "[complexity\ndeny = nope").unwrap();
        assert!(read(dir.path()).unwrap_err().contains("invalid"));
        // A missing table must fail, never fall back to a built-in default.
        dir.write(
            FILE,
            "[complexity]\nallow = []\ndeny = [\"clippy::all\"]\n[source_size]\nwarn = 1\nhard = 2\n[shards]\nmax_count = 1\n[formatting]\ncommand_line_budget = 1\n",
        )
        .unwrap();
        assert!(read(dir.path()).unwrap_err().contains("invalid"));
    }
}
