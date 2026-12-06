use std::{env, fs, path::Path, time::Instant};

use worldrunner_render_plan::gltf::{GltfOptions, load_glb};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let root = env::args_os().nth(1).ok_or("usage: gltf-check <directory>")?;
    let mut paths = Vec::new();
    collect_glbs(Path::new(&root), &mut paths)?;
    paths.sort();
    let mut loaded = 0_usize;
    let mut failures = 0_usize;
    let mut primitives = 0_usize;
    let mut vertices = 0_usize;
    for path in paths {
        let start = Instant::now();
        match fs::read(&path).and_then(|bytes| load_glb(&bytes, GltfOptions::default()).map_err(std::io::Error::other)) {
            Ok(asset) => {
                let file_primitives: usize = asset.meshes().iter().map(|mesh| mesh.primitives.len()).sum();
                let file_vertices: usize = asset.meshes().iter().flat_map(|mesh| &mesh.primitives).map(|primitive| primitive.positions.len()).sum();
                loaded += 1;
                primitives += file_primitives;
                vertices += file_vertices;
                println!("{}: primitives={file_primitives} vertices={file_vertices} textures={} elapsed_ms={}", path.display(), asset.textures().len(), start.elapsed().as_millis());
            }
            Err(error) => {
                failures += 1;
                println!("{}: ERROR {error}", path.display());
            }
        }
    }
    println!("total: files={} loaded={loaded} failed={failures} primitives={primitives} vertices={vertices}", loaded + failures);
    if failures != 0 {
        return Err(format!("{failures} glTF files failed").into());
    }
    Ok(())
}

fn collect_glbs(directory: &Path, paths: &mut Vec<std::path::PathBuf>) -> std::io::Result<()> {
    for entry in fs::read_dir(directory)? {
        let path = entry?.path();
        if path.is_dir() {
            collect_glbs(&path, paths)?;
        } else if path.extension().is_some_and(|extension| extension.eq_ignore_ascii_case("glb")) {
            paths.push(path);
        }
    }
    Ok(())
}
