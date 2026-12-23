mod logical;

pub use logical::{
    CatalogId, LogicalCatalog, LogicalCatalogBuilder, LogicalCatalogError, LogicalEntry,
    ResolvedResource,
};

use std::cmp::Ordering;
use std::collections::{BTreeMap, BTreeSet};
use thiserror::Error;
use worldrunner_asset_id::{ArtifactKind, ContentHash, LogicalAssetId, QualityTier};
use worldrunner_package::{AssetKey, PackageEntry, PackageManifest};

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ResolutionPolicy {
    pub art_sets: Vec<String>,
    pub platform_profiles: Vec<String>,
    pub maximum_quality: QualityTier,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ResolvedAsset {
    pub package_id: String,
    pub package_priority: i32,
    pub key: AssetKey,
    pub kind: ArtifactKind,
    pub content_hash: ContentHash,
    pub dependencies: Vec<LogicalAssetId>,
}

#[derive(Default)]
pub struct CatalogBuilder {
    packages: BTreeSet<String>,
    candidates: BTreeMap<LogicalAssetId, Vec<ResolvedAsset>>,
}

impl CatalogBuilder {
    pub fn new() -> Self {
        Self::default()
    }

    /// Mounts package entries, rejecting repeated complete asset keys atomically.
    ///
    /// Package ID errors take precedence over entry validation. Distinct keys may
    /// appear in any order, including different variants of the same logical asset.
    /// Key uniqueness is local to this package; other packages may mount the same key.
    pub fn mount(
        &mut self,
        manifest: &PackageManifest,
        entries: &[PackageEntry],
        priority: i32,
    ) -> Result<(), CatalogError> {
        if manifest.package_id.is_empty() {
            return Err(CatalogError::EmptyPackageId);
        }
        if self.packages.contains(&manifest.package_id) {
            return Err(CatalogError::DuplicatePackage(manifest.package_id.clone()));
        }
        let mut keys = BTreeSet::new();
        for entry in entries {
            if !keys.insert(&entry.key) {
                return Err(CatalogError::DuplicateAssetKey(entry.key.clone()));
            }
        }
        self.packages.insert(manifest.package_id.clone());
        for entry in entries {
            self.candidates
                .entry(entry.key.logical_id.clone())
                .or_default()
                .push(ResolvedAsset {
                    package_id: manifest.package_id.clone(),
                    package_priority: priority,
                    key: entry.key.clone(),
                    kind: entry.kind,
                    content_hash: entry.content_hash,
                    dependencies: entry.dependencies.clone(),
                });
        }
        Ok(())
    }

    pub fn build(mut self) -> Catalog {
        for candidates in self.candidates.values_mut() {
            candidates.sort_by(|left, right| {
                (&left.key.variant, left.package_priority, &left.package_id).cmp(&(
                    &right.key.variant,
                    right.package_priority,
                    &right.package_id,
                ))
            });
        }
        Catalog {
            candidates: self.candidates,
        }
    }
}

pub struct Catalog {
    candidates: BTreeMap<LogicalAssetId, Vec<ResolvedAsset>>,
}

impl Catalog {
    pub fn resolve(
        &self,
        logical_id: &LogicalAssetId,
        policy: &ResolutionPolicy,
    ) -> Result<ResolvedAsset, CatalogError> {
        let candidates = self
            .candidates
            .get(logical_id)
            .ok_or_else(|| CatalogError::AssetNotFound(logical_id.clone()))?;
        let mut compatible = candidates
            .iter()
            .filter_map(|candidate| rank(candidate, policy).map(|rank| (rank, candidate)))
            .collect::<Vec<_>>();
        compatible.sort_by(|(left_rank, left), (right_rank, right)| {
            compare_rank(left_rank, right_rank).then_with(|| left.package_id.cmp(&right.package_id))
        });
        let Some((best_rank, best)) = compatible.first() else {
            return Err(CatalogError::NoCompatibleVariant(logical_id.clone()));
        };
        if compatible
            .get(1)
            .is_some_and(|(second_rank, _)| second_rank == best_rank)
        {
            return Err(CatalogError::AmbiguousVariant(logical_id.clone()));
        }
        Ok((*best).clone())
    }

    pub fn resolve_dependency_order(
        &self,
        root: &LogicalAssetId,
        policy: &ResolutionPolicy,
    ) -> Result<Vec<ResolvedAsset>, CatalogError> {
        let mut visiting = BTreeSet::new();
        let mut visited = BTreeSet::new();
        let mut ordered = Vec::new();
        self.visit(root, policy, &mut visiting, &mut visited, &mut ordered)?;
        Ok(ordered)
    }

    fn visit(
        &self,
        logical_id: &LogicalAssetId,
        policy: &ResolutionPolicy,
        visiting: &mut BTreeSet<LogicalAssetId>,
        visited: &mut BTreeSet<LogicalAssetId>,
        ordered: &mut Vec<ResolvedAsset>,
    ) -> Result<(), CatalogError> {
        if visited.contains(logical_id) {
            return Ok(());
        }
        if !visiting.insert(logical_id.clone()) {
            return Err(CatalogError::DependencyCycle(logical_id.clone()));
        }
        let resolved = self.resolve(logical_id, policy)?;
        for dependency in &resolved.dependencies {
            self.visit(dependency, policy, visiting, visited, ordered)?;
        }
        visiting.remove(logical_id);
        visited.insert(logical_id.clone());
        ordered.push(resolved);
        Ok(())
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct CandidateRank {
    art_set: usize,
    platform_profile: usize,
    quality: QualityTier,
    package_priority: i32,
}

fn rank(candidate: &ResolvedAsset, policy: &ResolutionPolicy) -> Option<CandidateRank> {
    let art_set = policy
        .art_sets
        .iter()
        .position(|item| item == &candidate.key.variant.art_set)?;
    let platform_profile = policy
        .platform_profiles
        .iter()
        .position(|item| item == &candidate.key.variant.platform_profile)?;
    if candidate.key.variant.quality > policy.maximum_quality {
        return None;
    }
    Some(CandidateRank {
        art_set,
        platform_profile,
        quality: candidate.key.variant.quality,
        package_priority: candidate.package_priority,
    })
}

fn compare_rank(left: &CandidateRank, right: &CandidateRank) -> Ordering {
    left.art_set
        .cmp(&right.art_set)
        .then_with(|| left.platform_profile.cmp(&right.platform_profile))
        .then_with(|| right.quality.cmp(&left.quality))
        .then_with(|| right.package_priority.cmp(&left.package_priority))
}

#[derive(Debug, Error, PartialEq)]
pub enum CatalogError {
    #[error("package ID must not be empty")]
    EmptyPackageId,
    #[error("package {0} was mounted more than once")]
    DuplicatePackage(String),
    #[error("package contains duplicate asset key {0:?}")]
    DuplicateAssetKey(AssetKey),
    #[error("asset {0} is not present in the catalog")]
    AssetNotFound(LogicalAssetId),
    #[error("asset {0} has no variant compatible with the resolution policy")]
    NoCompatibleVariant(LogicalAssetId),
    #[error("asset {0} has multiple equally ranked variants")]
    AmbiguousVariant(LogicalAssetId),
    #[error("asset dependency graph contains a cycle at {0}")]
    DependencyCycle(LogicalAssetId),
}

#[cfg(test)]
mod tests {
    use super::*;
    use worldrunner_asset_id::{AssetVariant, ProvenanceClassification, SourceProvenance};
    use worldrunner_package::{PackageKind, PackageManifest};

    fn id(value: &str) -> LogicalAssetId {
        LogicalAssetId::new(value).unwrap()
    }

    fn manifest(package_id: &str) -> PackageManifest {
        PackageManifest {
            package_id: package_id.to_owned(),
            semantic_version: "1.0.0".to_owned(),
            package_kind: PackageKind::Development,
            content_schema: 1,
        }
    }

    fn entry(
        logical_id: &str,
        art_set: &str,
        quality: QualityTier,
        dependencies: &[&str],
    ) -> PackageEntry {
        PackageEntry {
            key: AssetKey {
                logical_id: id(logical_id),
                variant: AssetVariant {
                    art_set: art_set.to_owned(),
                    quality,
                    platform_profile: "portable".to_owned(),
                },
            },
            kind: ArtifactKind::Data,
            content_hash: ContentHash::of(logical_id.as_bytes()),
            uncompressed_length: 1,
            chunks: Vec::new(),
            dependencies: dependencies.iter().map(|value| id(value)).collect(),
            provenance: SourceProvenance {
                classification: ProvenanceClassification::Original,
                source_package: "test".to_owned(),
                source_virtual_path: logical_id.to_owned(),
                source_sha256: "00".repeat(32),
                importer_id: "test".to_owned(),
                importer_version: "1".to_owned(),
            },
        }
    }

    fn policy(maximum_quality: QualityTier) -> ResolutionPolicy {
        ResolutionPolicy {
            art_sets: vec!["upgraded".to_owned(), "legacy".to_owned()],
            platform_profiles: vec!["portable".to_owned()],
            maximum_quality,
        }
    }

    #[test]
    fn mount_rejects_duplicate_keys_without_mutating_builder() {
        let first = entry("test.first", "legacy", QualityTier::Baseline, &[]);
        let duplicate = entry("test.duplicate", "legacy", QualityTier::Baseline, &[]);
        let mut different_dependencies = duplicate.clone();
        different_dependencies.dependencies.push(id("test.first"));
        let mut builder = CatalogBuilder::new();
        let package = manifest("package");
        let error = builder
            .mount(
                &package,
                &[duplicate.clone(), first.clone(), different_dependencies],
                0,
            )
            .expect_err("duplicate complete asset keys must be rejected");
        assert_eq!(error, CatalogError::DuplicateAssetKey(duplicate.key));
        builder
            .mount(&package, &[first], 0)
            .expect("the package ID must remain available after rejection");
        let catalog = builder.build();
        let policy = policy(QualityTier::Baseline);
        assert_eq!(
            catalog
                .resolve(&id("test.first"), &policy)
                .unwrap()
                .package_id,
            "package"
        );
        let rejected_id = id("test.duplicate");
        assert_eq!(
            catalog.resolve(&rejected_id, &policy),
            Err(CatalogError::AssetNotFound(rejected_id))
        );
    }

    #[test]
    fn mount_keeps_distinct_unsorted_entries_and_cross_package_resolution() {
        let mut builder = CatalogBuilder::new();
        builder
            .mount(
                &manifest("base"),
                &[
                    entry("test.z", "legacy", QualityTier::Baseline, &[]),
                    entry("test.asset", "legacy", QualityTier::Baseline, &[]),
                    entry("test.asset", "upgraded", QualityTier::High, &[]),
                ],
                0,
            )
            .unwrap();
        builder
            .mount(
                &manifest("patch"),
                &[entry("test.asset", "legacy", QualityTier::Baseline, &[])],
                10,
            )
            .unwrap();
        let catalog = builder.build();
        assert_eq!(
            catalog
                .resolve(&id("test.asset"), &policy(QualityTier::Baseline))
                .unwrap()
                .package_id,
            "patch"
        );
        assert_eq!(
            catalog
                .resolve(&id("test.z"), &policy(QualityTier::Baseline))
                .unwrap()
                .package_id,
            "base"
        );
    }

    #[test]
    fn duplicate_package_id_error_precedes_entry_validation() {
        let duplicate_entries = [
            entry("test.asset", "legacy", QualityTier::Baseline, &[]),
            entry("test.asset", "legacy", QualityTier::Baseline, &[]),
        ];
        let mut builder = CatalogBuilder::new();
        builder
            .mount(&manifest("package"), &[], 0)
            .expect("initial mount succeeds");
        assert_eq!(
            builder.mount(&manifest("package"), &duplicate_entries, 0),
            Err(CatalogError::DuplicatePackage("package".to_owned()))
        );
        assert_eq!(
            builder.mount(&manifest(""), &duplicate_entries, 0),
            Err(CatalogError::EmptyPackageId)
        );
    }

    #[test]
    fn prefers_art_set_then_highest_allowed_quality_then_package_priority() {
        let mut builder = CatalogBuilder::new();
        builder
            .mount(
                &manifest("base"),
                &[
                    entry("test.asset", "legacy", QualityTier::Baseline, &[]),
                    entry("test.asset", "upgraded", QualityTier::Baseline, &[]),
                ],
                0,
            )
            .unwrap();
        builder
            .mount(
                &manifest("patch"),
                &[entry("test.asset", "upgraded", QualityTier::High, &[])],
                10,
            )
            .unwrap();
        let catalog = builder.build();
        let resolved = catalog
            .resolve(&id("test.asset"), &policy(QualityTier::High))
            .unwrap();
        assert_eq!(resolved.package_id, "patch");
        assert_eq!(resolved.key.variant.quality, QualityTier::High);
    }

    #[test]
    fn falls_back_to_available_quality() {
        let mut builder = CatalogBuilder::new();
        builder
            .mount(
                &manifest("base"),
                &[entry("test.asset", "legacy", QualityTier::Baseline, &[])],
                0,
            )
            .unwrap();
        let resolved = builder
            .build()
            .resolve(&id("test.asset"), &policy(QualityTier::Ultra))
            .unwrap();
        assert_eq!(resolved.key.variant.quality, QualityTier::Baseline);
    }

    #[test]
    fn dependency_plan_is_stable_and_dependency_first() {
        let mut builder = CatalogBuilder::new();
        builder
            .mount(
                &manifest("base"),
                &[
                    entry(
                        "test.material",
                        "legacy",
                        QualityTier::Baseline,
                        &["test.albedo", "test.normal"],
                    ),
                    entry("test.albedo", "legacy", QualityTier::Baseline, &[]),
                    entry("test.normal", "legacy", QualityTier::Baseline, &[]),
                ],
                0,
            )
            .unwrap();
        let order = builder
            .build()
            .resolve_dependency_order(&id("test.material"), &policy(QualityTier::Baseline))
            .unwrap();
        assert_eq!(
            order
                .iter()
                .map(|asset| asset.key.logical_id.as_str())
                .collect::<Vec<_>>(),
            vec!["test.albedo", "test.normal", "test.material"]
        );
    }

    #[test]
    fn equal_priority_override_is_rejected_as_ambiguous() {
        let mut builder = CatalogBuilder::new();
        builder
            .mount(
                &manifest("left"),
                &[entry("test.asset", "legacy", QualityTier::Baseline, &[])],
                0,
            )
            .unwrap();
        builder
            .mount(
                &manifest("right"),
                &[entry("test.asset", "legacy", QualityTier::Baseline, &[])],
                0,
            )
            .unwrap();
        assert_eq!(
            builder
                .build()
                .resolve(&id("test.asset"), &policy(QualityTier::Baseline)),
            Err(CatalogError::AmbiguousVariant(id("test.asset")))
        );
    }

    fn package_asset(logical_id: &str, dependencies: &[&str]) -> worldrunner_package::AssetInput {
        worldrunner_package::AssetInput {
            logical_id: id(logical_id),
            variant: AssetVariant {
                art_set: "legacy".to_owned(),
                quality: QualityTier::Baseline,
                platform_profile: "portable".to_owned(),
            },
            kind: ArtifactKind::Data,
            dependencies: dependencies.iter().map(|value| id(value)).collect(),
            provenance: SourceProvenance {
                classification: ProvenanceClassification::Original,
                source_package: "synthetic".to_owned(),
                source_virtual_path: logical_id.to_owned(),
                source_sha256: "00".repeat(32),
                importer_id: "synthetic".to_owned(),
                importer_version: "1".to_owned(),
            },
            bytes: logical_id.as_bytes().to_vec(),
        }
    }

    fn assert_decoded_package_dependency_order(
        manifest: &PackageManifest,
        entries: &[PackageEntry],
    ) {
        assert_eq!(manifest.package_id, "TestPack");
        assert_eq!(
            entries
                .iter()
                .map(|entry| entry.key.logical_id.as_str())
                .collect::<Vec<_>>(),
            ["a.root", "z.dependency"],
        );
        let mut builder = CatalogBuilder::new();
        builder.mount(manifest, entries, 0).unwrap();
        let order = builder
            .build()
            .resolve_dependency_order(&id("a.root"), &policy(QualityTier::Baseline))
            .unwrap();
        assert_eq!(
            order
                .iter()
                .map(|asset| (asset.key.logical_id.as_str(), asset.package_id.as_str()))
                .collect::<Vec<_>>(),
            [("z.dependency", "TestPack"), ("a.root", "TestPack")],
        );
    }

    #[test]
    fn dependency_order_uses_entries_decoded_by_both_package_readers() {
        use worldrunner_package::{FilePackage, Package, PackageBuilder, PackageLimits};

        let mut package_builder = PackageBuilder::new(manifest("TestPack"));
        package_builder.add(package_asset("a.root", &["z.dependency"]));
        package_builder.add(package_asset("z.dependency", &[]));
        let bytes = package_builder.build().unwrap().bytes;
        let memory_package = Package::parse(bytes.clone(), PackageLimits::default()).unwrap();
        assert_decoded_package_dependency_order(
            memory_package.manifest(),
            memory_package.entries(),
        );

        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join(format!(
            "../../target/catalog-package-read-{}.rdpack",
            std::process::id()
        ));
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, bytes).unwrap();
        let mut file_package = FilePackage::open(&path, PackageLimits::default()).unwrap();
        assert_decoded_package_dependency_order(file_package.manifest(), file_package.entries());
        for entry in memory_package.entries() {
            let expected = entry.key.logical_id.as_str().as_bytes();
            assert_eq!(memory_package.read(&entry.key).unwrap(), expected);
            assert_eq!(file_package.read(&entry.key).unwrap(), expected);
        }
        drop(file_package);
        std::fs::remove_file(path).unwrap();
    }
}

#[cfg(test)]
mod logical_tests;
