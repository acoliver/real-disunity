//! Keeps every ABI export reachable from an executable that links this crate as an rlib.
//!
//! The one engine image is the host executable itself: it links this crate, links with dynamic
//! export (`-rdynamic` on Linux, `-Wl,-export_dynamic` on macOS, and on Windows MSVC the `/EXPORT`
//! directives below) and the managed side binds its
//! `DllImport`s to the executable's own `disunity_*` functions. The `#[no_mangle]` items of an
//! rlib are linked only when something references them, so a function the Rust host never calls
//! would be left out and the managed side could not bind it. The table below holds the address of
//! every export; `build.rs` generates it from the same ABI sources as `abi/surface.g.txt`, so a
//! new export is pinned without a second list.

/// The addresses of the exported functions. A raw pointer is not `Sync` on its own; these are
/// addresses of immutable code that is never called through the table.
struct Pins<const N: usize>([*const (); N]);

// SAFETY: the table holds addresses of functions and is never written or read through.
unsafe impl<const N: usize> Sync for Pins<N> {}

include!(concat!(env!("OUT_DIR"), "/export_pins.g.rs"));

/// How many exports the table pins. A host calls this once at startup, which makes the linker keep
/// this object and with it every export the table names.
#[must_use]
pub fn pinned_export_count() -> usize {
    std::hint::black_box(&PINS).0.len()
}

/// The MSVC linker directives, one `/EXPORT:name` per exported function and separated by single
/// spaces, that make an executable linking this crate export the ABI.
#[must_use]
pub fn export_directives() -> &'static str {
    EXPORT_DIRECTIVES
}

/// The directive text as the bytes of the linker-directive section, which only an MSVC build
/// emits. The tests run it on every host so the byte copy is checked without a Windows linker.
#[cfg(any(test, all(target_os = "windows", target_env = "msvc")))]
const fn directive_bytes<const N: usize>(text: &str) -> [u8; N] {
    let text = text.as_bytes();
    let mut bytes = [0; N];
    let mut index = 0;
    while index < N {
        bytes[index] = text[index];
        index += 1;
    }
    bytes
}

#[cfg(test)]
mod tests {
    use super::{EXPORT_DIRECTIVES, directive_bytes, export_directives, pinned_export_count};

    fn surface_function_names() -> Vec<&'static str> {
        include_str!("../abi/surface.g.txt")
            .lines()
            .filter_map(|line| line.strip_prefix("fn "))
            .map(|line| line.split('(').next().expect("function name"))
            .collect()
    }

    #[test]
    fn every_function_of_the_abi_surface_is_pinned() {
        let surface = include_str!("../abi/surface.g.txt");
        let functions = surface
            .lines()
            .filter(|line| line.starts_with("fn "))
            .count();
        assert!(functions > 0);
        assert_eq!(pinned_export_count(), functions);
    }

    #[test]
    fn the_export_directives_name_each_function_of_the_abi_surface_once() {
        let mut names = surface_function_names();
        names.sort_unstable();
        let expected: Vec<String> = names.iter().map(|name| format!("/EXPORT:{name}")).collect();
        let found: Vec<&str> = export_directives().split(' ').collect();
        assert!(names.len() > 100, "the surface lists the ABI functions");
        assert_eq!(found, expected);
        assert_eq!(found.len(), pinned_export_count());
    }

    #[test]
    fn the_directive_section_holds_exactly_the_directive_text() {
        let bytes = directive_bytes::<{ EXPORT_DIRECTIVES.len() }>(EXPORT_DIRECTIVES);
        assert_eq!(bytes.as_slice(), export_directives().as_bytes());
        assert!(!bytes.is_empty());
        assert!(
            bytes
                .iter()
                .all(|byte| byte.is_ascii_graphic() || *byte == b' ')
        );
        assert_ne!(bytes.last(), Some(&b' '), "no trailing separator");
    }
}
