use super::{
    GltfError, GltfLimits,
    json_memory::{self, Record},
    limits::{Budget, check_limit},
};

pub(super) fn tables(l: GltfLimits) -> [(&'static str, usize); 13] {
    [
        ("nodes", l.max_nodes),
        ("meshes", l.max_meshes),
        ("accessors", l.max_accessors),
        ("materials", l.max_materials),
        ("images", l.max_images),
        ("textures", l.max_textures),
        ("buffers", l.max_buffers),
        ("bufferViews", l.max_buffer_views),
        ("samplers", l.max_samplers),
        ("scenes", l.max_scenes),
        ("cameras", l.max_cameras),
        ("skins", l.max_skins),
        ("animations", l.max_animations),
    ]
}

#[derive(Debug)]
pub(super) struct Scanned {
    items: usize,
    deferred: Option<GltfError>,
}

impl Scanned {
    pub(super) fn finish(self, bytes: &[u8]) -> Result<usize, GltfError> {
        if let Some(error) = self.deferred {
            // Probe only the version before rejecting. Reserved keys must never
            // reach the Value visitor, where some have special meaning.
            super::validation::preflight_version_only(bytes)?;
            return Err(error);
        }
        Ok(self.items)
    }
}

pub(super) fn scan(bytes: &[u8], limits: GltfLimits) -> Result<Scanned, GltfError> {
    let mut scan = Scan {
        bytes,
        depth_limit: limits.max_json_depth,
        tables: tables(limits),
        primitives: Budget::new("primitives", limits.max_primitives),
        items: Budget::new("JSON items", limits.max_json_items),
        node_limit: limits.max_nodes,
        light_limit: limits.max_lights,
        variant_limit: limits.max_variants,
        variant_bindings: Budget::new("variant bindings", limits.max_variant_bindings),
        nodes: 0,
        objects: 0,
        typed_bytes: Record::ROOT_BYTES,
        scene_roots: 0,
        children: 0,
        deferred: None,
    };
    scan.whitespace();
    if scan.bytes.first() != Some(&b'{') {
        return Err(GltfError::invalid("JSON root must be an object"));
    }
    scan.value(Context::Root, 0)?;
    scan.whitespace();
    if !scan.bytes.is_empty() {
        return Err(syntax());
    }
    // Scenes can precede nodes, so compare the largest lists against the
    // admitted node table after counting it. A list longer than the node
    // table names references no node can satisfy, so it is malformed data,
    // not a size limit.
    if scan.scene_roots > scan.nodes {
        scan.deferred
            .get_or_insert_with(|| GltfError::invalid("scene root list exceeds the node table"));
    }
    if scan.children > scan.nodes {
        scan.deferred
            .get_or_insert_with(|| GltfError::invalid("node child list exceeds the node table"));
    }
    json_memory::check(bytes.len(), scan.objects, scan.typed_bytes)?;
    Ok(Scanned {
        items: limits.max_json_items - scan.items.remaining(),
        deferred: scan.deferred,
    })
}

#[derive(Clone, Copy)]
enum Context {
    Root,
    PunctualLights,
    RootExtensions,
    RootVariants,
    PrimitiveExtensions,
    PrimitiveVariants,
    Mappings,
    Mapping,
    VariantBindings,
    Table(&'static str, usize),
    Mesh,
    Primitives,
    Primitive,
    Animation,
    Records(Record),
    Scene,
    Node,
    SceneRoots,
    Children,
    Other,
}

struct Scan<'a> {
    bytes: &'a [u8],
    depth_limit: usize,
    tables: [(&'static str, usize); 13],
    primitives: Budget,
    items: Budget,
    node_limit: usize,
    light_limit: usize,
    variant_limit: usize,
    variant_bindings: Budget,
    nodes: usize,
    objects: usize,
    typed_bytes: u64,
    scene_roots: usize,
    children: usize,
    deferred: Option<GltfError>,
}

fn syntax() -> GltfError {
    GltfError::invalid("malformed JSON structure")
}

impl<'a> Scan<'a> {
    fn whitespace(&mut self) {
        self.bytes = self.bytes.trim_ascii_start();
    }

    fn take(&mut self, byte: u8) -> bool {
        self.whitespace();
        if let Some(rest) = self.bytes.strip_prefix(&[byte]) {
            self.bytes = rest;
            return true;
        }
        false
    }

    fn string(&mut self) -> Result<&'a [u8], GltfError> {
        self.whitespace();
        let start = self.bytes;
        let mut rest = start.strip_prefix(b"\"").ok_or_else(syntax)?;
        while let Some((&byte, tail)) = rest.split_first() {
            rest = tail;
            match byte {
                b'"' => {
                    self.bytes = rest;
                    return start.get(..start.len() - rest.len()).ok_or_else(syntax);
                }
                b'\\' => rest = rest.get(1..).ok_or_else(syntax)?,
                _ => {}
            }
        }
        Err(syntax())
    }

    fn value(&mut self, context: Context, parent_depth: usize) -> Result<(), GltfError> {
        self.whitespace();
        self.items.charge(1)?;
        let depth = parent_depth + 1;
        match self.bytes.first() {
            Some(b'{') => {
                check_limit("JSON nesting depth", depth, self.depth_limit)?;
                self.object(context, depth)
            }
            Some(b'[') => {
                check_limit("JSON nesting depth", depth, self.depth_limit)?;
                self.array(context, depth)
            }
            Some(b'"') => self.string().map(|_| ()),
            _ => self.scalar(),
        }
    }

    fn scalar(&mut self) -> Result<(), GltfError> {
        // The DOM parser checks the token itself, including number grammar and UTF-8.
        let len = self
            .bytes
            .iter()
            .take_while(|b| !matches!(b, b',' | b']' | b'}' | b' ' | b'\n' | b'\t' | b'\r'))
            .count();
        if len == 0 {
            return Err(syntax());
        }
        self.bytes = self.bytes.get(len..).ok_or_else(syntax)?;
        Ok(())
    }

    fn object(&mut self, context: Context, depth: usize) -> Result<(), GltfError> {
        self.objects += 1;
        self.take(b'{');
        if self.take(b'}') {
            return Ok(());
        }
        loop {
            let key = self.string()?;
            if reserved_key(key) {
                self.deferred
                    .get_or_insert_with(|| GltfError::invalid("reserved JSON object key prefix"));
            }
            if !self.take(b':') {
                return Err(syntax());
            }
            self.items.charge(1)?;
            let child = self.field(context, key);
            if matches!(child, Context::Table("nodes", _)) {
                // serde_json keeps the last occurrence of a field.
                self.nodes = 0;
            }
            self.value(child, depth)?;
            if self.take(b'}') {
                return Ok(());
            }
            if !self.take(b',') {
                return Err(syntax());
            }
        }
    }

    fn field(&self, context: Context, key: &[u8]) -> Context {
        if !matches!(
            context,
            Context::Root
                | Context::PunctualLights
                | Context::RootExtensions
                | Context::RootVariants
                | Context::PrimitiveExtensions
                | Context::PrimitiveVariants
                | Context::Mapping
                | Context::Mesh
                | Context::Scene
                | Context::Node
                | Context::Primitive
                | Context::Animation
        ) {
            return Context::Other;
        }
        let mut ascii = [0; super::variants::EXT.len()];
        let Some(key) = field_name(key, &mut ascii) else {
            return Context::Other;
        };
        match (context, key) {
            (Context::RootExtensions, key) if key == super::lights::EXT.as_bytes() => {
                Context::PunctualLights
            }
            (Context::PunctualLights, b"lights") => Context::Table("lights", self.light_limit),
            (Context::Root, b"extensions") => Context::RootExtensions,
            (Context::Primitive, b"extensions") => Context::PrimitiveExtensions,
            (Context::RootExtensions, name) if name == super::variants::EXT.as_bytes() => {
                Context::RootVariants
            }
            (Context::PrimitiveExtensions, name) if name == super::variants::EXT.as_bytes() => {
                Context::PrimitiveVariants
            }
            (Context::RootVariants, b"variants") => Context::Table("variants", self.variant_limit),
            (Context::PrimitiveVariants, b"mappings") => Context::Mappings,
            (Context::Mapping, b"variants") => Context::VariantBindings,
            (Context::Root, key) => self
                .tables
                .iter()
                .find(|&&(name, _)| name.as_bytes() == key)
                .map_or(Context::Other, |&(name, limit)| Context::Table(name, limit)),
            (Context::Mesh, b"primitives") => Context::Primitives,
            (Context::Mesh | Context::Node, b"weights") => Context::Records(Record::MorphWeights),
            (Context::Primitive, b"targets") => Context::Records(Record::Targets),
            (Context::Animation, b"channels") => Context::Records(Record::Channels),
            (Context::Animation, b"samplers") => Context::Records(Record::AnimationSamplers),
            (Context::Scene, b"nodes") => Context::SceneRoots,
            (Context::Node, b"children") => Context::Children,
            _ => Context::Other,
        }
    }

    fn array(&mut self, context: Context, depth: usize) -> Result<(), GltfError> {
        self.take(b'[');
        if self.take(b']') {
            return Ok(());
        }
        let mut count = 0;
        loop {
            count += 1;
            self.items.charge(1)?;
            let child = self.array_entry(context, count)?;
            self.value(child, depth)?;
            if self.take(b']') {
                return Ok(());
            }
            if !self.take(b',') {
                return Err(syntax());
            }
        }
    }

    fn array_entry(&mut self, context: Context, count: usize) -> Result<Context, GltfError> {
        let child = match context {
            Context::Table("buffers", _) if count > 1 => {
                self.deferred
                    .get_or_insert_with(|| GltfError::unsupported("multiple buffers"));
                Context::Other
            }
            Context::Table(name, limit) => {
                check_limit(name, count, limit)?;
                self.typed_bytes += Record::table(name).bytes();
                match name {
                    "nodes" => {
                        self.nodes = count;
                        Context::Node
                    }
                    "meshes" => Context::Mesh,
                    "animations" => Context::Animation,
                    "scenes" => Context::Scene,
                    _ => Context::Other,
                }
            }
            Context::SceneRoots => {
                if let Err(error) = check_limit("scene roots", count, self.node_limit) {
                    self.deferred.get_or_insert(error);
                }
                self.scene_roots = self.scene_roots.max(count);
                Context::Other
            }
            Context::Children => {
                if let Err(error) = check_limit("node children", count, self.node_limit) {
                    self.deferred.get_or_insert(error);
                }
                self.children = self.children.max(count);
                Context::Other
            }
            Context::Primitives => {
                self.primitives.charge(1)?;
                self.typed_bytes += Record::Primitives.bytes();
                Context::Primitive
            }
            Context::Mappings => Context::Mapping,
            Context::VariantBindings => {
                self.variant_bindings.charge(1)?;
                self.typed_bytes += Record::VariantBindings.bytes();
                Context::Other
            }
            Context::Records(record) => {
                self.typed_bytes += record.bytes();
                Context::Other
            }
            _ => Context::Other,
        };
        Ok(child)
    }
}

const RESERVED_KEY_PREFIX: &[u8] = b"$serde_json::private::";

fn reserved_key(key: &[u8]) -> bool {
    let mut key = &key[1..key.len() - 1];
    // serde_json's Value visitor gives private tokens special meaning, including reparsing JSON.
    RESERVED_KEY_PREFIX
        .iter()
        .all(|&expected| next_ascii_key_byte(&mut key) == Some(expected))
}

fn field_name<'a>(key: &'a [u8], ascii: &'a mut [u8]) -> Option<&'a [u8]> {
    let mut key = &key[1..key.len() - 1];
    if !key.contains(&b'\\') {
        return Some(key);
    }
    for (index, byte) in ascii.iter_mut().enumerate() {
        if key.is_empty() {
            return ascii.get(..index);
        }
        *byte = next_ascii_key_byte(&mut key)?;
    }
    key.is_empty().then_some(ascii)
}

fn next_ascii_key_byte(key: &mut &[u8]) -> Option<u8> {
    let (&head, tail) = key.split_first()?;
    if head != b'\\' {
        *key = tail;
        return Some(head);
    }
    // None of the short JSON escapes decode to a byte in the identifiers we check.
    let (hex, tail) = tail.strip_prefix(b"u00")?.split_first_chunk::<2>()?;
    if !hex.iter().all(u8::is_ascii_hexdigit) {
        return None;
    }
    *key = tail;
    u8::from_str_radix(std::str::from_utf8(hex).ok()?, 16).ok()
}
