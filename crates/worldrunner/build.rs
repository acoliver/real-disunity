//! The executables and tests of this crate boot the managed host, which binds its imports to the
//! executable's own `disunity_*` exports. Link arguments do not reach dependents, so the
//! executable exports them here on Linux and macOS. A Windows MSVC executable needs no flag: the
//! linker directives that export each function are carried by the `disunity-ffi` object it links.

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    match std::env::var("CARGO_CFG_TARGET_OS").as_deref() {
        Ok("linux") => println!("cargo:rustc-link-arg=-rdynamic"),
        Ok("macos") => println!("cargo:rustc-link-arg=-Wl,-export_dynamic"),
        _ => {}
    }
}
