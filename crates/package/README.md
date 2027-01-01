## File sources

`MountTable` orders host directories, ZIP archives, and existing `DirHandle`s
under virtual paths. `root()` and `open()` return handles fixed to the mounts
present at creation. `host_dir()` creates a handle over one host directory
without adding a table mount. Archives are mounted with `mount_zip()` through a
handle, and `DirHandle::overlay_zip(at, name, limits)` adds an archive to that
handle at a relative virtual directory. Read-only access is preserved when a
handle is mounted elsewhere.

A handle supports file reads and seekable streams, merged directory listings,
metadata lookup, and writes through the highest-priority covering directory
mount. Read-only mounts and archives reject mutations rather than falling
through to lower mounts. `read_dir()` lists entries provided by mounts and does
not synthesize mount points.

# Package format

This crate builds and reads version 2 content-addressed packages.

## Version 2 index contract

The 64-byte header contains the `RDPACK01` magic, format version, a reserved u32 that must be zero, the index offset and byte length, and the content hash of the complete declared index extent. Readers reject invalid magic, unsupported versions, nonzero reserved values and invalid index extents before accessing the index body. The extent begins at or after the header and ends at the package end. Its bytes must decode as exactly one Postcard `PackageIndex`; any remaining bytes make the index extent invalid, even when they are included in the declared length and have a matching hash. Readers verify the hash before decoding, then enforce the configured entry limit and validate entries and blob extents.

## Typed logical asset IDs

Asset keys and dependency IDs in the index deserialize through `LogicalAssetId` validation. They must satisfy the canonical lowercase, namespaced ID rules enforced by `worldrunner-asset-id`; malformed strings fail package decoding as serialization errors. Serialization remains the same string representation. Package IDs are opaque manifest strings and are not parsed as logical asset IDs.

If an older package has a noncanonical asset key or dependency ID, correct the ID and its references in the authored inputs, then rebuild the package with `PackageBuilder`. The reader checks the declared index hash before validating typed IDs.
