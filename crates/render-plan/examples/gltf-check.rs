use std::{
    env, fs,
    path::{Path, PathBuf},
    time::Instant,
};

use worldrunner_render_plan::gltf::{GltfAsset, GltfOptions, load_glb_path};

#[derive(Default)]
struct Counts {
    primitives: usize,
    vertices: usize,
    textures: usize,
}

impl Counts {
    fn from_asset(asset: &GltfAsset) -> Self {
        let mut counts = Self {
            textures: asset.textures().len(),
            ..Self::default()
        };
        for primitive in asset.meshes().iter().flat_map(|m| &m.primitives) {
            counts.primitives += 1;
            counts.vertices += primitive.positions.len();
        }
        counts
    }
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut args = env::args_os().skip(1);
    let root = PathBuf::from(args.next().ok_or("usage: gltf-check <directory>")?);
    if args.next().is_some() {
        return Err("usage: gltf-check <directory>".into());
    }
    let mut paths = Vec::new();
    collect_glbs(&root, &mut paths)?;
    paths.sort();
    let start = Instant::now();
    let mut loaded = 0;
    let mut totals = Counts::default();
    for path in &paths {
        let file_start = Instant::now();
        let name = path.strip_prefix(&root)?.display();
        match load_glb_path(path, GltfOptions::default()) {
            Ok(asset) => {
                let Counts {
                    primitives,
                    vertices,
                    textures,
                } = Counts::from_asset(&asset);
                totals.primitives += primitives;
                totals.vertices += vertices;
                totals.textures += textures;
                loaded += 1;
                println!(
                    "{name}: primitives={primitives} vertices={vertices} textures={textures} elapsed_ms={}",
                    file_start.elapsed().as_millis()
                );
            }
            Err(error) => eprintln!("{name}: ERROR {error}"),
        }
    }
    let files = paths.len();
    let failed = files - loaded;
    let Counts {
        primitives,
        vertices,
        textures,
    } = totals;
    println!(
        "total: files={files} loaded={loaded} failed={failed} primitives={primitives} vertices={vertices} textures={textures} elapsed_ms={}",
        start.elapsed().as_millis()
    );
    if files == 0 || failed != 0 {
        return Err(format!("loaded {loaded} of {files} GLB files").into());
    }
    Ok(())
}

fn collect_glbs(directory: &Path, paths: &mut Vec<PathBuf>) -> std::io::Result<()> {
    for entry in fs::read_dir(directory)? {
        let entry = entry?;
        let file_type = entry.file_type()?;
        let path = entry.path();
        if file_type.is_dir() {
            collect_glbs(&path, paths)?;
        } else if file_type.is_file()
            && path
                .extension()
                .is_some_and(|extension| extension.eq_ignore_ascii_case("glb"))
        {
            paths.push(path);
        }
    }
    Ok(())
}
