//! Named shader values: what a material, a renderer's property block and the global shader
//! state each hold.
use super::{GraphicsError, RenderTextureId};

/// Longest property, keyword or pass name, in bytes.
pub const MAX_NAME_BYTES: usize = 256;
/// Most properties of one kind that one set of properties holds.
pub const MAX_PROPERTIES_PER_KIND: usize = 1024;
/// Most vectors or matrices one array property holds.
pub const MAX_PROPERTY_ARRAY_ELEMENTS: usize = 1023;

/// What a texture property names.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TextureRef {
    /// A texture the host reads by the identity it knows the texture by.
    Asset(u64),
    /// A render texture of the world.
    Render(RenderTextureId),
    /// The texture the global shader state holds under this property name when a compute
    /// dispatch is recorded. Only the bindings a compute shader stores take one; materials,
    /// property blocks, the global state itself and recorded offscreen work refuse it.
    Global(String),
    /// The temporary render texture recorded offscreen work allocated under this property name
    /// id, as it is when the host reaches the record. Only recorded blit and copy sources and
    /// globals that recorded work sets take one; materials, property blocks, the global state
    /// itself and compute bindings refuse it.
    Temporary(i32),
    /// No texture: the property is null in the game's own data.
    None,
    /// A texture the data names that the engine did not send: a destroyed render texture, a
    /// texture the engine could not store or one the importer did not build. Every use reads it
    /// as [`TextureRef::None`]; only the host's stand-in census tells the two apart.
    Unsent,
}

impl TextureRef {
    /// Whether the reference names no texture a host can read: [`TextureRef::None`] and
    /// [`TextureRef::Unsent`], which every use treats alike.
    #[must_use]
    pub fn is_unbound(&self) -> bool {
        matches!(self, Self::None | Self::Unsent)
    }
}

/// A texture property: the texture and the scale and offset the material applies to it.
#[derive(Clone, Debug, PartialEq)]
pub struct TextureSlot {
    pub texture: TextureRef,
    pub scale: [f32; 2],
    pub offset: [f32; 2],
}

impl Default for TextureSlot {
    /// No texture, scale one and offset zero.
    fn default() -> Self {
        Self {
            texture: TextureRef::None,
            scale: [1.0; 2],
            offset: [0.0; 2],
        }
    }
}

/// One named value to store in a set of [`ShaderProperties`].
#[derive(Clone, Debug, PartialEq)]
pub enum PropertyValue {
    Float(String, f32),
    Int(String, i32),
    Vector(String, [f32; 4]),
    /// Sixteen floats in column-major order.
    Matrix(String, [f32; 16]),
    Texture(String, TextureSlot),
    /// One to [`MAX_PROPERTY_ARRAY_ELEMENTS`] vectors, each x, y, z, w, in element order.
    VectorArray(String, Vec<[f32; 4]>),
    /// One to [`MAX_PROPERTY_ARRAY_ELEMENTS`] matrices in element order, each sixteen floats in
    /// column-major order: element `column * 4 + row`.
    MatrixArray(String, Vec<[f32; 16]>),
}

/// The colour property a material draws with. The managed `Material` stores `color` and
/// `SetColor` under it (csharp/Disunity/Material.cs), and a mesh slot's colour reads it first.
pub const MAIN_COLOR: &str = "_Color";
/// The colour property a material draws with when it has no [`MAIN_COLOR`].
pub const BASE_COLOR: &str = "_BaseColor";
/// The texture property the managed `mainTexture` and `SetTexture("_MainTex")` set
/// (csharp/Disunity/Material.cs), and the one a renderer draws its slot with.
pub const MAIN_TEXTURE: &str = "_MainTex";

/// Named shader values, one list per kind, each sorted by name. Setting a name that a list holds
/// replaces its value. A name may appear in several kinds.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ShaderProperties {
    pub floats: Vec<(String, f32)>,
    pub ints: Vec<(String, i32)>,
    pub vectors: Vec<(String, [f32; 4])>,
    pub matrices: Vec<(String, [f32; 16])>,
    pub textures: Vec<(String, TextureSlot)>,
    pub vector_arrays: Vec<(String, Vec<[f32; 4]>)>,
    pub matrix_arrays: Vec<(String, Vec<[f32; 16]>)>,
}

/// Replaces the value of `name` in a list sorted by name, or inserts it in place.
pub(super) fn upsert<T>(
    list: &mut Vec<(String, T)>,
    name: String,
    value: T,
) -> Result<(), GraphicsError> {
    match list.binary_search_by(|(held, _)| held.as_str().cmp(&name)) {
        Ok(index) => list[index].1 = value,
        Err(index) => {
            if list.len() >= MAX_PROPERTIES_PER_KIND {
                return Err(GraphicsError::TooManyProperties);
            }
            list.insert(index, (name, value));
        }
    }
    Ok(())
}

fn find_ref<'a, T>(list: &'a [(String, T)], name: &str) -> Option<&'a T> {
    let index = list
        .binary_search_by(|(held, _)| held.as_str().cmp(name))
        .ok()?;
    Some(&list[index].1)
}

fn find<T: Clone>(list: &[(String, T)], name: &str) -> Option<T> {
    find_ref(list, name).cloned()
}

fn same_floats(a: &[f32], b: &[f32]) -> bool {
    a.len() == b.len() && a.iter().zip(b).all(|(a, b)| a.to_bits() == b.to_bits())
}

fn same_array<const N: usize>(a: &[[f32; N]], b: &[[f32; N]]) -> bool {
    a.len() == b.len() && a.iter().zip(b).all(|(a, b)| same_floats(a, b))
}

/// The union of two lists sorted by name; where both hold a name, `over` wins. The result is not
/// held to the per-kind limit, which bounds what a caller stores, not what a snapshot merges.
fn merge_sorted<T: Clone>(base: &[(String, T)], over: &[(String, T)]) -> Vec<(String, T)> {
    let mut merged = Vec::with_capacity(base.len() + over.len());
    let (mut left, mut right) = (base.iter().peekable(), over.iter().peekable());
    loop {
        let next = match (left.peek(), right.peek()) {
            (Some((a, _)), Some((b, _))) => a.cmp(b),
            (Some(_), None) => std::cmp::Ordering::Less,
            (None, Some(_)) => std::cmp::Ordering::Greater,
            (None, None) => break,
        };
        match next {
            std::cmp::Ordering::Less => merged.extend(left.next().cloned()),
            std::cmp::Ordering::Greater => merged.extend(right.next().cloned()),
            std::cmp::Ordering::Equal => {
                left.next();
                merged.extend(right.next().cloned());
            }
        }
    }
    merged
}

/// Checks a property, keyword or pass name.
pub(super) fn check_name(name: &str) -> Result<(), GraphicsError> {
    if name.is_empty() || name.len() > MAX_NAME_BYTES {
        return Err(GraphicsError::InvalidName);
    }
    Ok(())
}

fn finite(values: &[f32]) -> Result<(), GraphicsError> {
    if values.iter().all(|value| value.is_finite()) {
        Ok(())
    } else {
        Err(GraphicsError::NotFinite)
    }
}

/// Checks the element count of an array property and that every component is finite.
fn check_array<const N: usize>(values: &[[f32; N]]) -> Result<(), GraphicsError> {
    if values.is_empty() || values.len() > MAX_PROPERTY_ARRAY_ELEMENTS {
        return Err(GraphicsError::InvalidPropertyArrayLength);
    }
    values.iter().try_for_each(|element| finite(element))
}

impl PropertyValue {
    /// The name the value is stored under.
    pub fn name(&self) -> &str {
        match self {
            Self::Float(name, _)
            | Self::Int(name, _)
            | Self::Vector(name, _)
            | Self::Matrix(name, _)
            | Self::Texture(name, _)
            | Self::VectorArray(name, _)
            | Self::MatrixArray(name, _) => name,
        }
    }

    /// Checks the name and that every float is finite. Whether a render texture is alive is the
    /// world's to check.
    pub fn validate(&self) -> Result<(), GraphicsError> {
        check_name(self.name())?;
        match self {
            Self::Float(_, value) => finite(&[*value]),
            Self::Int(..) => Ok(()),
            Self::Vector(_, value) => finite(value),
            Self::Matrix(_, value) => finite(value),
            Self::VectorArray(_, values) => check_array(values),
            Self::MatrixArray(_, values) => check_array(values),
            Self::Texture(_, slot) => {
                match &slot.texture {
                    TextureRef::Asset(0) => return Err(GraphicsError::InvalidTexture),
                    TextureRef::Global(name) => check_name(name)?,
                    _ => {}
                }
                finite(&slot.scale)?;
                finite(&slot.offset)
            }
        }
    }
}

fn same_texture(a: &TextureSlot, b: &TextureSlot) -> bool {
    a.texture == b.texture && same_floats(&a.scale, &b.scale) && same_floats(&a.offset, &b.offset)
}

fn same_named<T>(a: &[(String, T)], b: &[(String, T)], equal: impl Fn(&T, &T) -> bool) -> bool {
    a.len() == b.len()
        && a.iter()
            .zip(b)
            .all(|((name, x), (other, y))| name == other && equal(x, y))
}

impl ShaderProperties {
    /// Compares the names and values of each kind, including the exact bits of every float.
    #[must_use]
    pub fn same_bits(&self, other: &Self) -> bool {
        self.ints == other.ints
            && same_named(&self.floats, &other.floats, |a, b| {
                a.to_bits() == b.to_bits()
            })
            && same_named(&self.vectors, &other.vectors, |a, b| same_floats(a, b))
            && same_named(&self.matrices, &other.matrices, |a, b| same_floats(a, b))
            && same_named(&self.textures, &other.textures, same_texture)
            && same_named(&self.vector_arrays, &other.vector_arrays, |a, b| {
                same_array(a, b)
            })
            && same_named(&self.matrix_arrays, &other.matrix_arrays, |a, b| {
                same_array(a, b)
            })
    }

    // Shader inputs can distinguish signed zero. Compare only the value being written.
    pub(super) fn holds_value(&self, value: &PropertyValue) -> bool {
        match value {
            PropertyValue::Float(name, value) => self
                .float(name)
                .is_some_and(|held| held.to_bits() == value.to_bits()),
            PropertyValue::Int(name, value) => self.int(name) == Some(*value),
            PropertyValue::Vector(name, value) => {
                find_ref(&self.vectors, name).is_some_and(|held| same_floats(held, value))
            }
            PropertyValue::Matrix(name, value) => {
                find_ref(&self.matrices, name).is_some_and(|held| same_floats(held, value))
            }
            PropertyValue::Texture(name, value) => {
                find_ref(&self.textures, name).is_some_and(|held| same_texture(held, value))
            }
            PropertyValue::VectorArray(name, value) => {
                find_ref(&self.vector_arrays, name).is_some_and(|held| same_array(held, value))
            }
            PropertyValue::MatrixArray(name, value) => {
                find_ref(&self.matrix_arrays, name).is_some_and(|held| same_array(held, value))
            }
        }
    }

    /// Stores a value, replacing the one of the same kind and name.
    pub fn set(&mut self, value: PropertyValue) -> Result<(), GraphicsError> {
        value.validate()?;
        match value {
            PropertyValue::Float(name, value) => upsert(&mut self.floats, name, value),
            PropertyValue::Int(name, value) => upsert(&mut self.ints, name, value),
            PropertyValue::Vector(name, value) => upsert(&mut self.vectors, name, value),
            PropertyValue::Matrix(name, value) => upsert(&mut self.matrices, name, value),
            PropertyValue::Texture(name, value) => upsert(&mut self.textures, name, value),
            PropertyValue::VectorArray(name, value) => upsert(&mut self.vector_arrays, name, value),
            PropertyValue::MatrixArray(name, value) => upsert(&mut self.matrix_arrays, name, value),
        }
    }

    pub fn float(&self, name: &str) -> Option<f32> {
        find(&self.floats, name)
    }

    pub fn int(&self, name: &str) -> Option<i32> {
        find(&self.ints, name)
    }

    pub fn vector(&self, name: &str) -> Option<[f32; 4]> {
        find(&self.vectors, name)
    }

    pub fn matrix(&self, name: &str) -> Option<[f32; 16]> {
        find(&self.matrices, name)
    }

    pub fn texture(&self, name: &str) -> Option<TextureSlot> {
        find(&self.textures, name)
    }

    /// A copy of the vectors stored under `name`, in element order.
    pub fn vector_array(&self, name: &str) -> Option<Vec<[f32; 4]>> {
        find(&self.vector_arrays, name)
    }

    /// A copy of the matrices stored under `name`, in element order.
    pub fn matrix_array(&self, name: &str) -> Option<Vec<[f32; 16]>> {
        find(&self.matrix_arrays, name)
    }

    /// The values of both sets; where both hold a name of one kind, `over` wins.
    #[must_use]
    pub fn merged_with(&self, over: &Self) -> Self {
        Self {
            floats: merge_sorted(&self.floats, &over.floats),
            ints: merge_sorted(&self.ints, &over.ints),
            vectors: merge_sorted(&self.vectors, &over.vectors),
            matrices: merge_sorted(&self.matrices, &over.matrices),
            textures: merge_sorted(&self.textures, &over.textures),
            vector_arrays: merge_sorted(&self.vector_arrays, &over.vector_arrays),
            matrix_arrays: merge_sorted(&self.matrix_arrays, &over.matrix_arrays),
        }
    }

    /// Whether no value of any kind is stored.
    pub fn is_empty(&self) -> bool {
        self.floats.is_empty()
            && self.ints.is_empty()
            && self.vectors.is_empty()
            && self.matrices.is_empty()
            && self.textures.is_empty()
            && self.vector_arrays.is_empty()
            && self.matrix_arrays.is_empty()
    }
}
