//! Generates the exported functions from `exports.txt` into `OUT_DIR`.

#[path = "src/list.rs"]
mod list;

use std::path::PathBuf;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    println!("cargo:rerun-if-changed=exports.txt");
    println!("cargo:rerun-if-changed=src/list.rs");
    let text =
        std::fs::read_to_string("exports.txt").map_err(|error| format!("exports.txt: {error}"))?;
    let entries = list::parse(&text).map_err(|error| format!("exports.txt: {error}"))?;
    let out = PathBuf::from(std::env::var_os("OUT_DIR").ok_or("OUT_DIR is not set")?);
    std::fs::write(out.join("entries.rs"), list::generate(&entries))?;
    Ok(())
}
