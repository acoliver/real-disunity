use super::{
    GltfError, GltfLimits,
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

pub(super) fn scan(bytes: &[u8], limits: GltfLimits) -> Result<(), GltfError> {
    let mut scan = Scan {
        bytes,
        // Keep this walk within serde_json's own recursion ceiling even if the caller raises it.
        depth_limit: limits.max_json_depth.min(127),
        tables: tables(limits),
        primitives: Budget::new("primitives", limits.max_primitives),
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
    Ok(())
}

#[derive(Clone, Copy)]
enum Context {
    Root,
    Table(&'static str, usize),
    Mesh,
    Primitives,
    Other,
}

struct Scan<'a> {
    bytes: &'a [u8],
    depth_limit: usize,
    tables: [(&'static str, usize); 13],
    primitives: Budget,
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
        self.take(b'{');
        if self.take(b'}') {
            return Ok(());
        }
        loop {
            let key = self.string()?;
            if !self.take(b':') {
                return Err(syntax());
            }
            let child = self.field(context, key)?;
            self.value(child, depth)?;
            if self.take(b'}') {
                return Ok(());
            }
            if !self.take(b',') {
                return Err(syntax());
            }
        }
    }

    fn field(&self, context: Context, key: &[u8]) -> Result<Context, GltfError> {
        if !matches!(context, Context::Root | Context::Mesh) {
            return Ok(Context::Other);
        }
        // No relevant ASCII key can be longer than this even when fully escaped.
        if key.len() > 2 + 6 * "bufferViews".len() {
            return Ok(Context::Other);
        }
        let key: std::borrow::Cow<'_, str> = if key.contains(&b'\\') {
            serde_json::from_slice::<String>(key)
                .map_err(gltf::Error::Deserialize)?
                .into()
        } else {
            std::str::from_utf8(key.get(1..key.len() - 1).ok_or_else(syntax)?)
                .map_err(|_| syntax())?
                .into()
        };
        if matches!(context, Context::Mesh) {
            return Ok(if key == "primitives" {
                Context::Primitives
            } else {
                Context::Other
            });
        }
        Ok(self
            .tables
            .iter()
            .find(|&&(name, _)| name == key)
            .map_or(Context::Other, |&(name, limit)| Context::Table(name, limit)))
    }

    fn array(&mut self, context: Context, depth: usize) -> Result<(), GltfError> {
        self.take(b'[');
        if self.take(b']') {
            return Ok(());
        }
        let mut count = 0;
        loop {
            count += 1;
            match context {
                Context::Table(name, limit) => check_limit(name, count, limit)?,
                Context::Primitives => self.primitives.charge(1)?,
                _ => {}
            }
            let child = if matches!(context, Context::Table("meshes", _)) {
                Context::Mesh
            } else {
                Context::Other
            };
            self.value(child, depth)?;
            if self.take(b']') {
                return Ok(());
            }
            if !self.take(b',') {
                return Err(syntax());
            }
        }
    }
}
