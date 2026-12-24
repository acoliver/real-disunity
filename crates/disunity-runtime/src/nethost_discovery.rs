use std::cmp::Reverse;
use std::path::Path;
use std::path::PathBuf;

#[derive(Clone, Debug)]
pub(crate) struct PackRoot {
    pub(crate) path: PathBuf,
    source: &'static str,
}

impl PackRoot {
    pub(crate) fn new(path: impl Into<PathBuf>, source: &'static str) -> Self {
        Self {
            path: path.into(),
            source,
        }
    }
}

pub(crate) fn discover_nethost(rid: &str, roots: &[PackRoot]) -> Result<PathBuf, String> {
    let filename = static_library_name(rid);
    for root in roots {
        if let Some(found) = find_in_root(root, rid, filename) {
            return Ok(found);
        }
    }
    let searched = roots
        .iter()
        .map(|root| format!("{} ({})", root.path.display(), root.source))
        .collect::<Vec<_>>()
        .join(", ");
    Err(format!(
        "No usable .NET 8+ nethost pack for target RID {rid}; expected packs/Microsoft.NETCore.App.Host.{rid}/<version>/runtimes/{rid}/native/{filename}. Searched DOTNET_ROOT, dotnet --list-sdks and standard install roots: {searched}. Install the SDK apphost pack for {rid} or set DOTNET_ROOT to an installation that contains it."
    ))
}

pub(crate) fn discover_with_command_reason(
    rid: &str,
    roots: &[PackRoot],
    command_reason: &str,
) -> Result<PathBuf, String> {
    discover_nethost(rid, roots).map_err(|discovery_error| {
        format!("{discovery_error} dotnet --list-sdks discovery reason: {command_reason}")
    })
}

pub(crate) fn include_discovery_errors(
    result: Result<PathBuf, String>,
    explicit_error: Option<&str>,
) -> Result<PathBuf, String> {
    result.map_err(|later_error| match explicit_error {
        Some(explicit_error) => {
            format!("{later_error} Explicit DOTNET_ROOT search: {explicit_error}")
        }
        None => later_error,
    })
}

pub(crate) fn apphost_packs(root: &Path, rid: &str) -> PathBuf {
    root.join("packs")
        .join(format!("Microsoft.NETCore.App.Host.{rid}"))
}

fn find_in_root(root: &PackRoot, rid: &str, filename: &str) -> Option<PathBuf> {
    let packs = apphost_packs(&root.path, rid);
    let mut candidates = std::fs::read_dir(&packs)
        .ok()?
        .filter_map(Result::ok)
        .filter_map(|entry| {
            let name = entry.file_name().into_string().ok()?;
            let version = parse_version(&name)?;
            (version.numbers[0] >= 8).then_some((version, entry.path()))
        })
        .collect::<Vec<_>>();
    candidates.sort_by_key(|(version, _)| Reverse(version.clone()));
    candidates.into_iter().find_map(|(_, version_path)| {
        let native = version_path.join("runtimes").join(rid).join("native");
        let library = native.join(filename);
        library.is_file().then_some(library)
    })
}

#[derive(Clone, PartialEq, Eq, PartialOrd, Ord)]
struct PackVersion {
    numbers: [u64; 3],
    stable: bool,
    suffix: Vec<VersionPart>,
}

#[derive(Clone, PartialEq, Eq, PartialOrd, Ord)]
enum VersionPart {
    Number(u64),
    Text(String),
}

fn parse_version(value: &str) -> Option<PackVersion> {
    let (base, suffix) = value
        .split_once('-')
        .map_or((value, None), |(base, suffix)| (base, Some(suffix)));
    let mut parts = base.split('.').map(str::parse::<u64>);
    let numbers = [
        parts.next()?.ok()?,
        parts.next()?.ok()?,
        parts.next()?.ok()?,
    ];
    if parts.next().is_some() {
        return None;
    }
    let stable = suffix.is_none();
    let suffix = suffix
        .into_iter()
        .flat_map(|suffix| suffix.split('.'))
        .map(|part| {
            if part.is_empty() || !part.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-') {
                return None;
            }
            Some(
                part.parse()
                    .map_or_else(|_| VersionPart::Text(part.to_owned()), VersionPart::Number),
            )
        })
        .collect::<Option<_>>()?;
    Some(PackVersion {
        numbers,
        stable,
        suffix,
    })
}

fn static_library_name(rid: &str) -> &'static str {
    if rid.starts_with("win-") {
        "libnethost.lib"
    } else {
        "libnethost.a"
    }
}

pub(crate) fn target_rid(os: &str, env: &str, arch: &str) -> Result<&'static str, String> {
    match (os, env, arch) {
        ("linux", "musl", "x86_64") => Ok("linux-musl-x64"),
        ("linux", "musl", "aarch64") => Ok("linux-musl-arm64"),
        ("linux", "musl", "arm") => Ok("linux-musl-arm"),
        ("linux", "gnu", "x86_64") => Ok("linux-x64"),
        ("linux", "gnu", "aarch64") => Ok("linux-arm64"),
        ("linux", "gnu", "arm") => Ok("linux-arm"),
        ("macos", _, "x86_64") => Ok("osx-x64"),
        ("macos", _, "aarch64") => Ok("osx-arm64"),
        ("windows", "msvc", "x86_64") => Ok("win-x64"),
        ("windows", "msvc", "aarch64") => Ok("win-arm64"),
        ("windows", "msvc", "x86") => Ok("win-x86"),
        _ => Err(format!(
            "Unsupported .NET nethost target: os={os}, env={env}, arch={arch}"
        )),
    }
}

pub(crate) fn sdk_roots(
    dotnet_root: Option<PathBuf>,
    sdk_output: &str,
    standard: &[PathBuf],
) -> Vec<PackRoot> {
    let mut roots = Vec::new();
    let mut add = |path: PathBuf, source| {
        if !roots.iter().any(|root: &PackRoot| root.path == path) {
            roots.push(PackRoot::new(path, source));
        }
    };
    if let Some(root) = dotnet_root {
        add(root, "DOTNET_ROOT");
    }
    for line in sdk_output.lines() {
        if let Some((_, sdk_directory)) = line
            .trim_end()
            .strip_suffix(']')
            .and_then(|line| line.rsplit_once(" ["))
            && let Some(root) = Path::new(sdk_directory).parent()
        {
            add(root.to_path_buf(), "dotnet --list-sdks");
        }
    }
    for root in standard {
        add(root.clone(), "standard install location");
    }
    roots
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::path::{Path, PathBuf};
    use std::sync::atomic::{AtomicUsize, Ordering};

    use super::{PackRoot, discover_nethost};

    static NEXT_FIXTURE: AtomicUsize = AtomicUsize::new(0);

    struct Fixture(PathBuf);

    impl Fixture {
        fn new() -> Self {
            let path = std::env::temp_dir().join(format!(
                "rd-nethost-test-{}-{}",
                std::process::id(),
                NEXT_FIXTURE.fetch_add(1, Ordering::Relaxed)
            ));
            fs::create_dir_all(&path).unwrap();
            Self(path)
        }
        fn path(&self) -> &Path {
            &self.0
        }
    }

    impl Drop for Fixture {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn add_pack(root: &Path, rid: &str, version: &str, library: bool) {
        let native = root
            .join("packs")
            .join(format!("Microsoft.NETCore.App.Host.{rid}"))
            .join(version)
            .join("runtimes")
            .join(rid)
            .join("native");
        fs::create_dir_all(&native).unwrap();
        if library {
            fs::write(native.join(super::static_library_name(rid)), b"fixture").unwrap();
        }
    }

    const RID: &str = "linux-x64";
    const OTHER_RID: &str = "osx-arm64";

    #[test]
    fn maps_target_platform_rather_than_the_build_host() {
        use super::target_rid;
        assert_eq!(
            target_rid("linux", "musl", "aarch64").unwrap(),
            "linux-musl-arm64"
        );
        assert_eq!(target_rid("macos", "", "aarch64").unwrap(), "osx-arm64");
        assert_eq!(target_rid("windows", "msvc", "x86").unwrap(), "win-x86");
        assert!(target_rid("linux", "gnu", "riscv64").is_err());
        assert_eq!(super::static_library_name("win-x64"), "libnethost.lib");
    }

    #[test]
    fn picks_highest_numeric_net8_pack_with_matching_rid() {
        let fixture = Fixture::new();

        add_pack(fixture.path(), RID, "8.0.9", true);
        add_pack(fixture.path(), RID, "8.0.33", true);
        add_pack(fixture.path(), RID, "8.0.33-preview.2", true);
        add_pack(fixture.path(), OTHER_RID, "9.0.1", true);
        let roots = [PackRoot::new(fixture.path(), "DOTNET_ROOT")];
        let result = discover_nethost(RID, &roots).unwrap();
        assert!(result.to_string_lossy().contains("8.0.33"));
        assert!(result.ends_with(super::static_library_name(RID)));
    }

    #[test]
    fn ignores_old_malformed_and_missing_library_packs() {
        let fixture = Fixture::new();
        add_pack(fixture.path(), RID, "7.0.20", true);
        add_pack(fixture.path(), RID, "not-a-version", true);
        add_pack(fixture.path(), RID, "8.0.30", false);

        add_pack(fixture.path(), RID, "8.0.31", true);
        let roots = [PackRoot::new(fixture.path(), "SDK")];
        assert!(
            discover_nethost(RID, &roots)
                .unwrap()
                .to_string_lossy()
                .contains("8.0.31")
        );
    }

    #[test]
    fn reports_searched_roots_and_expected_file_when_no_pack_is_usable() {
        let fixture = Fixture::new();
        let roots = [PackRoot::new(fixture.path(), "DOTNET_ROOT")];
        let error = discover_nethost(RID, &roots).unwrap_err();
        assert!(error.contains(RID));
        assert!(error.contains(super::static_library_name(RID)));
        assert!(error.contains(&fixture.path().display().to_string()));
    }

    #[test]
    fn preserves_root_source_priority_and_dotnet_sdk_roots() {
        let first = Fixture::new();
        let second = Fixture::new();
        add_pack(first.path(), RID, "8.0.10", true);
        add_pack(second.path(), RID, "8.0.40", true);
        let roots = [
            PackRoot::new(first.path(), "DOTNET_ROOT"),
            PackRoot::new(second.path(), "SDK"),
        ];
        assert!(
            discover_nethost(RID, &roots)
                .unwrap()
                .to_string_lossy()
                .contains("8.0.10")
        );
        let parsed = super::sdk_roots(None, "8.0.100 [/sdk/root/sdk]", &[]);
        assert_eq!(parsed[0].path, PathBuf::from("/sdk/root"));
    }

    #[test]
    fn failed_sdk_command_still_finds_a_standard_root() {
        let standard = Fixture::new();
        add_pack(standard.path(), RID, "8.0.40", true);
        let roots = [PackRoot::new(standard.path(), "standard install location")];
        let found =
            super::discover_with_command_reason(RID, &roots, "exit status: 1; denied").unwrap();
        assert!(found.ends_with(super::static_library_name(RID)));
    }

    #[test]
    fn failed_sdk_command_reason_is_added_to_missing_pack_error() {
        let standard = Fixture::new();
        let roots = [PackRoot::new(standard.path(), "standard install location")];
        let error = super::discover_with_command_reason(
            RID,
            &roots,
            "exit status: 1; SDK directory is unreadable",
        )
        .unwrap_err();
        assert!(error.contains(&standard.path().display().to_string()));
        assert!(error.contains("exit status: 1; SDK directory is unreadable"));
    }

    #[test]
    fn includes_explicit_root_and_later_discovery_errors() {
        let standard = Fixture::new();
        let roots = [PackRoot::new(standard.path(), "standard install location")];
        let error = super::include_discovery_errors(
            discover_nethost(RID, &roots),
            Some("explicit pack missing"),
        )
        .unwrap_err();
        assert!(error.contains("explicit pack missing"));
        assert!(error.contains(&standard.path().display().to_string()));
    }

    #[test]
    fn omits_explicit_root_error_when_none_was_recorded() {
        let standard = Fixture::new();
        let roots = [PackRoot::new(standard.path(), "standard install location")];
        let error =
            super::include_discovery_errors(discover_nethost(RID, &roots), None).unwrap_err();
        assert!(!error.contains("Explicit DOTNET_ROOT search"));
        assert!(error.contains(&standard.path().display().to_string()));
    }
}
