use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use crate::metadata::{self, Metadata, Package};
use crate::quality_rules::{self, Layers as LayerRules};

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Layer {
    Foundation,
    World,
    Bridge,
    Graphics,
    Facade,
    Host,
    Managed,
    Tool,
    Game,
}

impl Layer {
    pub fn name(self) -> &'static str {
        match self {
            Self::Foundation => "foundation",
            Self::World => "world",
            Self::Bridge => "bridge",
            Self::Graphics => "graphics",
            Self::Facade => "facade",
            Self::Host => "host",
            Self::Managed => "managed",
            Self::Tool => "tool",
            Self::Game => "game",
        }
    }

    pub fn parse(name: &str) -> Result<Self, String> {
        Ok(match name {
            "foundation" => Self::Foundation,
            "world" => Self::World,
            "bridge" => Self::Bridge,
            "graphics" => Self::Graphics,
            "facade" => Self::Facade,
            "host" => Self::Host,
            "managed" => Self::Managed,
            "tool" => Self::Tool,
            "game" => Self::Game,
            other => return Err(format!("unknown layer `{other}` in quality rules")),
        })
    }

    pub fn cpu(self, rules: &LayerRules) -> bool {
        rules.cpu.iter().any(|name| name == self.name())
    }

    fn allows(self, other: Self, rules: &LayerRules) -> bool {
        rules
            .allowed
            .get(self.name())
            .is_some_and(|targets| targets.iter().any(|target| target == other.name()))
    }
}

fn layer_rules(root: &Path) -> Result<LayerRules, String> {
    Ok(quality_rules::read(root)?.layers)
}

fn classify_with(rules: &LayerRules, root: &Path, package: &Package) -> Result<Layer, String> {
    let manifest = metadata::canonical(&package.manifest_path)?;
    let relative = manifest.strip_prefix(root).map_err(|_| {
        format!(
            "workspace package {} is outside {}",
            package.name,
            root.display()
        )
    })?;
    if relative.starts_with("games") {
        return Ok(Layer::Game);
    }
    rules
        .packages
        .get(&package.name)
        .map(|name| Layer::parse(name))
        .transpose()?
        .ok_or_else(|| {
            format!(
                "unclassified workspace package `{}`; assign an explicit layer",
                package.name
            )
        })
}

pub fn workspace_layers(data: &Metadata) -> Result<BTreeMap<String, Layer>, String> {
    let root = metadata::canonical(&data.workspace_root)?;
    let rules = layer_rules(&root)?;
    data.packages
        .iter()
        .filter(|p| data.workspace_members.contains(&p.id))
        .map(|p| classify_with(&rules, &root, p).map(|layer| (p.name.clone(), layer)))
        .collect()
}

pub fn check(data: &Metadata) -> Result<(), String> {
    let root = metadata::canonical(&data.workspace_root)?;
    let rules = layer_rules(&root)?;
    let layers = workspace_layers(data)?;
    let mut errors = Vec::new();
    for package in &data.packages {
        check_paths(
            &root,
            package,
            layers.get(&package.name).copied(),
            &mut errors,
        )?;
        if let Some(layer) = layers.get(&package.name)
            && data.workspace_members.contains(&package.id)
        {
            check_edges(&rules, package, *layer, &layers, &mut errors);
        }
    }
    let roots: Vec<_> = data
        .packages
        .iter()
        .filter(|p| {
            data.workspace_members.contains(&p.id)
                && layers.get(&p.name).is_some_and(|layer| layer.cpu(&rules))
        })
        .collect();
    errors.extend(cpu_graph_errors(&rules, data, &roots)?);
    crate::finish("dependency/layer", &errors)
}

fn check_paths(
    root: &Path,
    package: &Package,
    layer: Option<Layer>,
    errors: &mut Vec<String>,
) -> Result<(), String> {
    for dependency in &package.dependencies {
        if let Some(path) = &dependency.path {
            let path = metadata::canonical(path)?;
            let shell = path.strip_prefix(root).is_ok_and(|relative| {
                relative.starts_with("games") || relative.starts_with("tools")
            });
            if shell && layer.is_some_and(|layer| !matches!(layer, Layer::Game | Layer::Tool)) {
                errors.push(format!(
                    "engine package {} must not depend on games/tools path {}",
                    package.name,
                    path.display()
                ));
            }
            if !path.starts_with(root) {
                errors.push(format!(
                    "{} -> {}: local dependency escapes workspace: {}",
                    package.name,
                    dependency.name,
                    path.display()
                ));
            }
        }
    }
    Ok(())
}

fn check_edges(
    rules: &LayerRules,
    package: &Package,
    layer: Layer,
    layers: &BTreeMap<String, Layer>,
    errors: &mut Vec<String>,
) {
    for dependency in &package.dependencies {
        if let Some(other) = layers.get(&dependency.name).copied().or_else(|| {
            rules
                .packages
                .get(&dependency.name)
                .and_then(|name| Layer::parse(name).ok())
        }) && !layer.allows(other, rules)
        {
            errors.push(format!(
                "layer violation: {} ({layer:?}) -> {} ({other:?})",
                package.name, dependency.name
            ));
        }
        if layer.cpu(rules) && forbidden(rules, &dependency.name) {
            errors.push(format!(
                "CPU package {} declares GPU/CLR dependency {}",
                package.name, dependency.name
            ));
        }
        check_engine_wgpu_declaration(package, layer, dependency, errors);
    }
}

fn check_engine_wgpu_declaration(
    package: &Package,
    layer: Layer,
    dependency: &crate::metadata::Dependency,
    errors: &mut Vec<String>,
) {
    if dependency.name != "wgpu" || !is_engine_crate_package(package) {
        return;
    }
    if layer == Layer::Graphics
        || matches!(
            package.name.as_str(),
            "worldrunner-scene-viewer" | "worldrunner-play"
        )
    {
        return;
    }
    errors.push(format!(
        "engine package {} ({layer:?}) declares a direct wgpu dependency",
        package.name
    ));
}

fn is_engine_crate_package(package: &Package) -> bool {
    package
        .manifest_path
        .parent()
        .and_then(|dir| dir.parent())
        .is_some_and(|parent| parent.file_name().is_some_and(|name| name == "crates"))
}

pub fn forbidden(rules: &LayerRules, name: &str) -> bool {
    rules.forbidden_names.iter().any(|exact| exact == name)
        || rules
            .forbidden_prefixes
            .iter()
            .any(|prefix| name == prefix || name.starts_with(&format!("{prefix}-")))
}

pub fn cpu_graph_errors(
    rules: &LayerRules,
    data: &Metadata,
    roots: &[&Package],
) -> Result<Vec<String>, String> {
    let packages: BTreeMap<_, _> = data.packages.iter().map(|p| (p.id.as_str(), p)).collect();
    let nodes: BTreeMap<_, _> = data
        .resolve
        .nodes
        .iter()
        .map(|n| (n.id.as_str(), n))
        .collect();
    let mut errors = Vec::new();
    for root in roots {
        let mut pending = vec![(root.id.as_str(), root.name.clone())];
        let mut seen = BTreeSet::new();
        while let Some((id, chain)) = pending.pop() {
            if !seen.insert(id) {
                continue;
            }
            let package = packages
                .get(id)
                .ok_or_else(|| format!("metadata graph references missing package {id}"))?;
            if forbidden(rules, &package.name) {
                errors.push(format!("CPU graph reaches GPU/CLR: {chain}"));
            }
            let node = nodes
                .get(id)
                .ok_or_else(|| format!("metadata graph lacks node {id}"))?;
            for edge in &node.deps {
                let next = packages.get(edge.pkg.as_str()).ok_or_else(|| {
                    format!("metadata graph references missing package {}", edge.pkg)
                })?;
                pending.push((edge.pkg.as_str(), format!("{chain} -> {}", next.name)));
            }
        }
    }
    Ok(errors)
}

pub fn check_facade(root: &Path) -> Result<(), String> {
    let rules = layer_rules(root)?;
    let graph = metadata::facade_graph(root)?;
    let facade: Vec<_> = graph
        .packages
        .iter()
        .filter(|p| p.name == "worldrunner")
        .collect();
    if facade.len() != 1 {
        return Err("facade probe must resolve exactly one worldrunner package".into());
    }
    crate::finish(
        "facade no-default CPU",
        &cpu_graph_errors(&rules, &graph, &facade)?,
    )
}

#[cfg(test)]
mod tests;
