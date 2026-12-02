# Package format

This crate builds and reads version 2 content-addressed packages.

## Version 2 index contract

The 64-byte header contains the `RDPACK01` magic, format version, a reserved u32 that must be zero, the index offset and byte length, and the content hash of the complete declared index extent. Readers reject invalid magic, unsupported versions, nonzero reserved values and invalid index extents before accessing the index body. The extent begins at or after the header and ends at the package end. Its bytes must decode as exactly one Postcard `PackageIndex`; any remaining bytes make the index extent invalid, even when they are included in the declared length and have a matching hash. Readers verify the hash before decoding, then enforce the configured entry limit and validate entries and blob extents.
