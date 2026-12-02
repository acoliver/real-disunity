use super::*;
use worldrunner_asset_id::{ProvenanceClassification, QualityTier, SourceProvenance};

fn input(id: &str, bytes: &[u8]) -> AssetInput {
    AssetInput {
        logical_id: LogicalAssetId::new(id).unwrap(),
        variant: AssetVariant {
            art_set: "test".to_owned(),
            quality: QualityTier::Baseline,
            platform_profile: "portable".to_owned(),
        },
        kind: ArtifactKind::Data,
        dependencies: Vec::new(),
        provenance: SourceProvenance {
            classification: ProvenanceClassification::Original,
            source_package: "test".to_owned(),
            source_virtual_path: id.to_owned(),
            source_sha256: "00".repeat(32),
            importer_id: "test".to_owned(),
            importer_version: "1".to_owned(),
        },
        bytes: bytes.to_vec(),
    }
}

fn manifest() -> PackageManifest {
    PackageManifest {
        package_id: "test.package".to_owned(),
        semantic_version: "0.1.0".to_owned(),
        package_kind: PackageKind::Development,
        content_schema: 1,
    }
}

fn key() -> AssetKey {
    AssetKey {
        logical_id: LogicalAssetId::new("test.alpha").unwrap(),
        variant: AssetVariant {
            art_set: "test".to_owned(),
            quality: QualityTier::Baseline,
            platform_profile: "portable".to_owned(),
        },
    }
}

#[test]
fn build_is_independent_of_input_order() {
    let mut left = PackageBuilder::new(manifest());
    left.add(input("test.alpha", b"alpha"));
    left.add(input("test.beta", b"beta"));
    let mut right = PackageBuilder::new(manifest());
    right.add(input("test.beta", b"beta"));
    right.add(input("test.alpha", b"alpha"));
    assert_eq!(left.build().unwrap().bytes, right.build().unwrap().bytes);
}

#[test]
fn package_validates_and_reads_assets() {
    let mut builder = PackageBuilder::new(manifest());
    builder.add(input("test.alpha", b"alpha"));
    let built = builder.build().unwrap();
    let package = Package::parse(built.bytes, PackageLimits::default()).unwrap();
    assert_eq!(package.read(&key()).unwrap(), b"alpha");
}

#[test]
fn compresses_and_reassembles_independent_chunks() {
    let bytes = vec![0x5a; 600_000];
    let mut builder = PackageBuilder::with_policy(
        manifest(),
        BuildPolicy {
            chunk_bytes: 128 * 1024,
            ..BuildPolicy::default()
        },
    );
    builder.add(input("test.alpha", &bytes));
    let built = builder.build().unwrap();
    assert!(built.bytes.len() < bytes.len() / 10);
    let package = Package::parse(built.bytes, PackageLimits::default()).unwrap();
    let entry = &package.entries()[0];
    assert!(entry.chunks.len() > 1);
    assert!(
        entry
            .chunks
            .iter()
            .all(|chunk| chunk.codec == ChunkCodec::Zstd)
    );
    assert_eq!(package.read(&key()).unwrap(), bytes);
}

#[test]
fn dependencies_are_sorted_and_deduplicated() {
    let mut asset = input("test.alpha", b"alpha");
    asset.dependencies = vec![
        LogicalAssetId::new("test.gamma").unwrap(),
        LogicalAssetId::new("test.beta").unwrap(),
        LogicalAssetId::new("test.gamma").unwrap(),
    ];
    let mut builder = PackageBuilder::new(manifest());
    builder.add(asset);
    let package = Package::parse(builder.build().unwrap().bytes, PackageLimits::default()).unwrap();
    assert_eq!(
        package.entries()[0].dependencies,
        vec![
            LogicalAssetId::new("test.beta").unwrap(),
            LogicalAssetId::new("test.gamma").unwrap(),
        ]
    );
}

#[test]
fn file_backed_package_reads_only_requested_assets() {
    let mut builder = PackageBuilder::new(manifest());
    builder.add(input("test.alpha", b"alpha"));
    builder.add(input("test.beta", &vec![0x42; 300_000]));
    let bytes = builder.build().unwrap().bytes;
    let path = std::env::temp_dir().join(format!(
        "real-disunity-package-file-read-{}.rdpack",
        std::process::id()
    ));
    std::fs::write(&path, bytes).unwrap();
    let mut package = FilePackage::open(&path, PackageLimits::default()).unwrap();
    assert_eq!(package.entries().len(), 2);
    assert_eq!(package.read(&key()).unwrap(), b"alpha");
    std::fs::remove_file(path).unwrap();
}

#[test]
fn tampered_index_is_rejected() {
    let mut builder = PackageBuilder::new(manifest());
    builder.add(input("test.alpha", b"alpha"));
    let mut bytes = builder.build().unwrap().bytes;
    let last = bytes.len() - 1;
    bytes[last] ^= 1;
    assert!(matches!(
        Package::parse(bytes, PackageLimits::default()),
        Err(PackageError::IndexHashMismatch)
    ));
}

fn append_checksummed_index_suffix(mut bytes: Vec<u8>) -> Vec<u8> {
    let index_offset = usize::try_from(read_u64(&bytes, 16).unwrap()).unwrap();
    bytes.push(0x7f);
    let index_length = bytes.len() - index_offset;
    bytes[24..32].copy_from_slice(&u64::try_from(index_length).unwrap().to_le_bytes());
    let hash = ContentHash::of(&bytes[index_offset..]);
    bytes[32..64].copy_from_slice(&hash.0);
    bytes
}

fn corrupt_reserved_field(mut bytes: Vec<u8>) -> Vec<u8> {
    bytes[12..16].copy_from_slice(&1_u32.to_le_bytes());
    bytes
}

fn assert_reserved_header_error<T>(result: Result<T, PackageError>) {
    match result {
        Err(error) => assert_eq!(
            error.to_string(),
            "package header reserved field is nonzero"
        ),
        Ok(_) => panic!("nonzero reserved header was accepted"),
    }
}

#[test]
fn package_reader_rejects_reserved_header_before_index_errors() {
    let mut builder = PackageBuilder::new(manifest());
    builder.add(input("test.alpha", b"alpha"));
    let valid = builder.build().unwrap().bytes;
    assert_reserved_header_error(Package::parse(
        corrupt_reserved_field(valid.clone()),
        PackageLimits::default(),
    ));

    let mut invalid_index = valid;
    let last = invalid_index.len() - 1;
    invalid_index[last] ^= 1;
    assert_reserved_header_error(Package::parse(
        corrupt_reserved_field(invalid_index),
        PackageLimits::default(),
    ));
}

#[test]
fn file_reader_rejects_reserved_header_before_index_errors() {
    let mut builder = PackageBuilder::new(manifest());
    builder.add(input("test.alpha", b"alpha"));
    let valid = builder.build().unwrap().bytes;
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join(format!(
        "../../target/package-reserved-header-{}.rdpack",
        std::process::id()
    ));
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();

    std::fs::write(&path, corrupt_reserved_field(valid.clone())).unwrap();
    assert_reserved_header_error(FilePackage::open(&path, PackageLimits::default()));

    let mut invalid_index = valid;
    let last = invalid_index.len() - 1;
    invalid_index[last] ^= 1;
    std::fs::write(&path, corrupt_reserved_field(invalid_index)).unwrap();
    assert_reserved_header_error(FilePackage::open(&path, PackageLimits::default()));
    std::fs::remove_file(path).unwrap();
}

#[test]
fn package_reader_rejects_checksummed_index_suffix() {
    let mut builder = PackageBuilder::new(manifest());
    builder.add(input("test.alpha", b"alpha"));
    let bytes = append_checksummed_index_suffix(builder.build().unwrap().bytes);

    assert!(matches!(
        Package::parse(bytes, PackageLimits::default()),
        Err(PackageError::InvalidIndexExtent)
    ));
}

#[test]
fn file_reader_rejects_checksummed_index_suffix() {
    let mut builder = PackageBuilder::new(manifest());
    builder.add(input("test.alpha", b"alpha"));
    let bytes = append_checksummed_index_suffix(builder.build().unwrap().bytes);
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join(format!(
        "../../target/package-index-suffix-{}.rdpack",
        std::process::id()
    ));
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(&path, bytes).unwrap();

    let result = FilePackage::open(&path, PackageLimits::default());
    std::fs::remove_file(path).unwrap();
    assert!(matches!(result, Err(PackageError::InvalidIndexExtent)));
}

fn replace_index_string(mut bytes: Vec<u8>, old: &str, new: &str) -> Vec<u8> {
    assert_eq!(old.len(), new.len());
    let index_offset = usize::try_from(read_u64(&bytes, 16).unwrap()).unwrap();
    let index_length = usize::try_from(read_u64(&bytes, 24).unwrap()).unwrap();
    let index_end = index_offset + index_length;
    let index = &bytes[index_offset..index_end];
    let mut matches = index
        .windows(old.len())
        .enumerate()
        .filter(|(_, window)| *window == old.as_bytes());
    let (position, _) = matches.next().expect("typed ID exists in the index");
    assert!(matches.next().is_none(), "{old} must appear exactly once");
    let start = index_offset + position;
    bytes[start..start + old.len()].copy_from_slice(new.as_bytes());
    let hash = ContentHash::of(&bytes[index_offset..index_end]);
    bytes[32..64].copy_from_slice(&hash.0);
    bytes
}

fn malformed_typed_id_package(key: bool) -> Vec<u8> {
    let mut manifest = manifest();
    manifest.package_id = "opaque package id: accepted as supplied".to_owned();
    let mut asset = input("test.alpha", b"payload");
    asset.provenance.source_virtual_path = "fixture/data".to_owned();
    asset
        .dependencies
        .push(LogicalAssetId::new("test.bravo").unwrap());
    let mut builder = PackageBuilder::new(manifest);
    builder.add(asset);
    let valid = builder.build().unwrap().bytes;
    let (old, new) = if key {
        ("test.alpha", "Test.alpha")
    } else {
        ("test.bravo", "Test.bravo")
    };
    let malformed = replace_index_string(valid.clone(), old, new);
    assert_eq!(malformed.len(), valid.len());
    assert_eq!(&malformed[..32], &valid[..32]);
    assert_ne!(&malformed[32..64], &valid[32..64]);
    let index_offset = usize::try_from(read_u64(&malformed, 16).unwrap()).unwrap();
    let index_length = usize::try_from(read_u64(&malformed, 24).unwrap()).unwrap();
    assert_eq!(
        ContentHash::of(&malformed[index_offset..index_offset + index_length]).0,
        malformed[32..64]
    );
    malformed
}

fn is_typed_id_deserialization_error(result: &Result<(), PackageError>) -> bool {
    matches!(
        result,
        Err(PackageError::Serialization(postcard::Error::SerdeDeCustom))
    )
}

#[test]
fn package_reader_rejects_independently_malformed_typed_ids() {
    let outcomes = [true, false].map(|key| {
        is_typed_id_deserialization_error(
            &Package::parse(malformed_typed_id_package(key), PackageLimits::default()).map(|_| ()),
        )
    });
    assert_eq!(outcomes, [true, true]);
}

#[test]
fn file_reader_rejects_independently_malformed_typed_ids() {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join(format!(
        "../../target/package-malformed-typed-id-{}.rdpack",
        std::process::id()
    ));
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    let outcomes = [true, false].map(|key| {
        std::fs::write(&path, malformed_typed_id_package(key)).unwrap();
        is_typed_id_deserialization_error(
            &FilePackage::open(&path, PackageLimits::default()).map(|_| ()),
        )
    });
    std::fs::remove_file(path).unwrap();
    assert_eq!(outcomes, [true, true]);
}

#[test]
fn canonical_asset_ids_and_opaque_package_ids_round_trip() {
    let mut manifest = manifest();
    manifest.package_id = "opaque package id: accepted as supplied".to_owned();
    let mut builder = PackageBuilder::new(manifest.clone());
    builder.add(input("test.alpha", b"payload"));
    let package = Package::parse(builder.build().unwrap().bytes, PackageLimits::default()).unwrap();

    assert_eq!(package.manifest().package_id, manifest.package_id);
    assert_eq!(package.entries()[0].key.logical_id.as_str(), "test.alpha");
    assert_eq!(package.read(&key()).unwrap(), b"payload");
}
