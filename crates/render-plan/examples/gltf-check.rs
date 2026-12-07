use std::{
    collections::{BTreeMap, BTreeSet},
    env, fs,
    path::{Path, PathBuf},
    time::Instant,
};

use worldrunner_render_plan::gltf::{GltfAsset, GltfOptions, GltfSpace, StockLoss, load_glb_path};

#[derive(Default)]
struct Counts {
    primitives: usize,
    vertices: usize,
    textures: usize,
    collapsed: usize,
    reversed: usize,
}

impl Counts {
    fn from_asset(asset: &GltfAsset) -> Self {
        let mut counts = Self {
            textures: asset.textures().len(),
            ..Self::default()
        };
        for primitive in asset.meshes().iter().flat_map(|m| &m.primitives) {
            counts.primitives += 1;
            counts.vertices += primitive.positions().len();
            counts.collapsed += primitive.collapsed_after_rounding();
            counts.reversed += primitive.reversed_after_rounding();
        }
        counts
    }
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut args = env::args_os().skip(1);
    let root = PathBuf::from(args.next().ok_or(usage())?);
    let require_strict = match args.next().as_deref() {
        None => false,
        Some(arg) if arg == "--require-strict" && args.next().is_none() => true,
        _ => return Err(usage().into()),
    };
    let mut paths = Vec::new();
    collect_glbs(&root, &mut paths)?;
    paths.sort();
    let start = Instant::now();
    let mut loaded = 0;
    let mut strict_failed = 0;
    let mut lossy_failed = 0;
    let mut loss_counts = BTreeMap::new();
    let mut unrecognized_counts: BTreeMap<String, usize> = BTreeMap::new();
    let mut primary_counts = BTreeMap::new();
    let mut totals = Counts::default();
    for path in &paths {
        let file_start = Instant::now();
        let name = path.strip_prefix(&root)?.display();
        match load_glb_path(
            path,
            GltfOptions {
                space: GltfSpace::EngineScene,
                ..GltfOptions::default()
            },
        ) {
            Ok(asset) => {
                let Counts {
                    primitives,
                    vertices,
                    textures,
                    collapsed,
                    reversed,
                } = Counts::from_asset(&asset);
                totals.primitives += primitives;
                totals.vertices += vertices;
                totals.textures += textures;
                totals.collapsed += collapsed;
                totals.reversed += reversed;
                loaded += 1;
                let (strict, lossy) = report_stock(
                    asset,
                    &name.to_string(),
                    &mut loss_counts,
                    &mut unrecognized_counts,
                    &mut primary_counts,
                )?;
                strict_failed += strict;
                lossy_failed += lossy;
                println!(
                    "{name}: primitives={primitives} vertices={vertices} textures={textures} collapsed_after_rounding={collapsed} reversed_after_rounding={reversed} elapsed_ms={}",
                    file_start.elapsed().as_millis()
                );
            }
            Err(error) => {
                eprintln!("{name}: ERROR {error}");
            }
        }
    }
    let files = paths.len();
    let failed = files - loaded;
    let Counts {
        primitives,
        vertices,
        textures,
        collapsed,
        reversed,
    } = totals;
    println!(
        "total: files={files} loaded={loaded} failed={failed} strict_failed_primitives={strict_failed} lossy_failed_primitives={lossy_failed} primitives={primitives} vertices={vertices} textures={textures} collapsed_after_rounding={collapsed} reversed_after_rounding={reversed} elapsed_ms={}",
        start.elapsed().as_millis()
    );
    for (reason, count) in primary_counts {
        println!("strict primary: {count} {reason}");
    }
    for (loss, count) in loss_counts {
        println!("lossy converted: {count} {loss}");
    }
    for (extension, count) in unrecognized_counts {
        println!("lossy unrecognized extension: {count} {extension}");
    }
    if files == 0 || failed != 0 {
        return Err(format!("loaded {loaded} of {files} GLB files").into());
    }
    if require_strict && strict_failed != 0 {
        return Err(format!("{strict_failed} primitives fail strict stock conversion").into());
    }
    Ok(())
}

fn usage() -> &'static str {
    "usage: gltf-check <directory> [--require-strict]"
}

fn report_stock(
    asset: GltfAsset,
    file: &str,
    loss_counts: &mut BTreeMap<StockLoss, usize>,
    unrecognized_counts: &mut BTreeMap<String, usize>,
    primary_counts: &mut BTreeMap<String, usize>,
) -> Result<(usize, usize), Box<dyn std::error::Error>> {
    let mut strict_failed = 0;
    let mut lossy_failed = 0;
    let mut strict_errors = BTreeSet::new();
    let mut lossy_errors = BTreeSet::new();
    let mut losses = BTreeSet::new();
    for primitive in asset.meshes().iter().flat_map(|mesh| &mesh.primitives) {
        if let Err(error) = asset.validate_stock(primitive) {
            strict_failed += 1;
            strict_errors.insert(error.to_string());
            *primary_counts.entry(error.reason).or_insert(0) += 1;
        }
    }
    let parts = asset.into_parts();
    for primitive in parts.meshes.into_iter().flat_map(|mesh| mesh.primitives) {
        let index = primitive.material;
        let material = match index {
            Some(index) => parts.materials.get(index),
            None => parts.default_material.as_ref(),
        }
        .ok_or("missing validated material")?;
        match primitive.into_stock_with_losses(material, parts.white_texture) {
            Ok((_, _, dropped)) => {
                for loss in dropped {
                    let description = match loss {
                        StockLoss::UnrecognizedExtension { index } => {
                            let name = &material.extensions.unrecognized[index];
                            *unrecognized_counts.entry(name.clone()).or_insert(0) += 1;
                            name.clone()
                        }
                        _ => {
                            *loss_counts.entry(loss).or_insert(0) += 1;
                            loss.to_string()
                        }
                    };
                    losses.insert((index, description));
                }
            }
            Err(error) => {
                lossy_failed += 1;
                lossy_errors.insert(error.to_string());
            }
        }
    }
    for error in strict_errors {
        println!("{file}: STRICT {error}");
    }
    for (index, loss) in losses {
        let name = index
            .and_then(|index| parts.materials.get(index))
            .and_then(|m| m.name.as_deref());
        println!("{file}: LOSSY material {name:?} (index {index:?}), {loss}");
    }
    for error in lossy_errors {
        println!("{file}: LOSSY ERROR {error}");
    }
    Ok((strict_failed, lossy_failed))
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
