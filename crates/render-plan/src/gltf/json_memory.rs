use gltf::json;

use super::{GltfError, limits};

// Two scanner items pay for each array slot or object member. An array's Vec
// starts with four slots and otherwise grows by doubling. Even a singleton's
// four 80-byte slots fit. IndexMap stores a hash, 24-byte key and up to 80-byte
// Value per entry, plus a hash-table index and control byte per bucket. Spare
// slots from growth fit within 320 bytes per live member after initial capacity.
// BTreeMap nodes have up to 11 entries; a non-root node has at least five.
// The per-object charge covers the first BTreeMap node (632-byte leaf and up to
// 96 bytes of children) or IndexMap's initial entry and bucket allocations.
const ITEM_BYTES: u64 = 160;
const OBJECT_BYTES: u64 = 768;
const ENCODED_OBJECT_RECORD_BUDGET: usize = 232 * 1024 * 1024;

// A decoded string payload fits its encoded token, and serde_json's reusable
// escape scratch can have up to twice the token's length in capacity. Charge
// both at once. The estimate uses 64-bit layouts even on 32-bit. It excludes
// serde's buffered copy of unknown extension payloads kept in the typed document
// and overlapping old and new DOM buffers during growth. The quarter of i32::MAX
// target leaves headroom for those unmodeled allocations, the encoded GLB buffer
// itself and other loader allocations. It is not a peak-memory bound.
const ESTIMATE: u64 =
    limits::MAX_JSON_ITEMS as u64 * ITEM_BYTES + ENCODED_OBJECT_RECORD_BUDGET as u64;
// The estimate is built from constants. Check the layout assertions with the other map:
// cargo check -p worldrunner-render-plan --features gltf,serde_json/preserve_order --tests
const _: () = assert!(
    ESTIMATE < i32::MAX as u64 / 4,
    "glTF JSON estimate exceeds the 32-bit budget"
);
const _: () = assert!(
    size_of::<serde_json::Value>() <= 80,
    "glTF JSON Value layout outgrew its budget"
);

pub(super) fn check(encoded: usize, objects: usize, typed_bytes: u64) -> Result<(), GltfError> {
    let bytes = 3 * encoded as u64 + objects as u64 * OBJECT_BYTES + typed_bytes;
    if bytes > ENCODED_OBJECT_RECORD_BUDGET as u64 {
        return Err(GltfError::Limit {
            resource: "JSON encoded, object and typed record bytes",
            limit: ENCODED_OBJECT_RECORD_BUDGET,
        });
    }
    Ok(())
}

// The byte counts use measured 64-bit gltf-json layouts, allowing for the
// larger map header in records that can hold an IndexMap. from_value exposes
// the sequence length to serde, which bounds the initial reservation and
// doubles capacity if the reservation is insufficient. Charge three live-record
// sizes to include the old and new typed vector buffers during that growth.
macro_rules! record_sizes {
    ($($variant:ident: $size:literal => $ty:ty),+ $(,)?) => {
        #[derive(Clone, Copy)]
        pub(super) enum Record { $($variant),+ }

        impl Record {
            pub(super) fn bytes(self) -> u64 {
                3 * match self { $(Self::$variant => $size),+ }
            }
        }

        $(const _: () = assert!(size_of::<$ty>() <= $size, concat!(stringify!($ty), " outgrew its JSON record budget"));)+
    };
}

record_sizes!(
    Accessors: 328 => json::Accessor,
    Animations: 144 => json::Animation,
    AnimationSamplers: 12 => json::animation::Sampler,
    Buffers: 128 => json::Buffer,
    BufferViews: 144 => json::buffer::View,
    Cameras: 288 => json::Camera,
    Channels: 16 => json::animation::Channel,
    Images: 152 => json::Image,
    Lights: 64 => super::GltfLight,
    Materials: 1472 => (json::Material, super::material_factors::StockPrecision<Option<f64>>),
    Meshes: 144 => json::Mesh,
    MorphWeights: 4 => f32,
    Nodes: 288 => json::Node,
    Primitives: 144 => json::mesh::Primitive,
    Samplers: 104 => json::texture::Sampler,
    Scenes: 120 => json::Scene,
    Skins: 136 => json::Skin,
    Targets: 24 => json::mesh::MorphTarget,
    Textures: 112 => json::Texture,
    Variants: 24 => String,
    VariantBindings: 16 => (usize, usize),
);

impl Record {
    pub(super) const ROOT_BYTES: u64 = 544;

    pub(super) fn table(name: &str) -> Self {
        match name {
            "accessors" => Self::Accessors,
            "animations" => Self::Animations,
            "buffers" => Self::Buffers,
            "bufferViews" => Self::BufferViews,
            "cameras" => Self::Cameras,
            "images" => Self::Images,
            "lights" => Self::Lights,
            "materials" => Self::Materials,
            "meshes" => Self::Meshes,
            "nodes" => Self::Nodes,
            "samplers" => Self::Samplers,
            "scenes" => Self::Scenes,
            "skins" => Self::Skins,
            "textures" => Self::Textures,
            "variants" => Self::Variants,
            _ => unreachable!("scanner tables have a typed record size"),
        }
    }
}

const _: () = assert!(size_of::<json::Root>() as u64 <= Record::ROOT_BYTES);
