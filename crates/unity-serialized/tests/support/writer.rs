//! Writers for the particle values, the inverse of the readers under test. Tests build
//! synthetic objects in code with these, so no test depends on a game.

use worldrunner_unity_serialized::{object::PPtr, write::ObjectWriter};

/// One animation-curve key, as written by [`curve`].
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Key {
    pub time: f32,
    pub value: f32,
    pub in_slope: f32,
    pub out_slope: f32,
    pub weighted_mode: i32,
    pub in_weight: f32,
    pub out_weight: f32,
}

/// A min-max curve to write: a mode, the scalar pair, and the maximum and minimum curves.
#[derive(Clone, Debug, PartialEq)]
pub struct CurveSpec {
    pub mode: i32,
    pub scalar_max: f32,
    pub scalar_min: f32,
    pub max_keys: Vec<Key>,
    pub min_keys: Vec<Key>,
}

impl CurveSpec {
    /// A constant curve with no keys, as most serialized fields hold.
    pub fn constant(scalar_max: f32, scalar_min: f32) -> Self {
        Self {
            mode: 0,
            scalar_max,
            scalar_min,
            max_keys: Vec::new(),
            min_keys: Vec::new(),
        }
    }

    /// A curve-mode curve with the given keys and scalar pair.
    pub fn curved(
        mode: i32,
        scalar_max: f32,
        scalar_min: f32,
        max_keys: Vec<Key>,
        min_keys: Vec<Key>,
    ) -> Self {
        Self {
            mode,
            scalar_max,
            scalar_min,
            max_keys,
            min_keys,
        }
    }
}

/// A gradient to write: eight colour keys, eight colour and alpha times, and the four
/// trailer bytes.
#[derive(Clone, Debug, PartialEq)]
pub struct GradientSpec {
    pub colors: [[f32; 4]; 8],
    pub color_times: [u16; 8],
    pub alpha_times: [u16; 8],
    pub mode: u8,
    pub color_space: i8,
    pub color_key_count: u8,
    pub alpha_key_count: u8,
}

impl GradientSpec {
    /// White at time 0 and time 1, with two colour and two alpha keys.
    pub fn white() -> Self {
        let mut colors = [[0.0; 4]; 8];
        colors[0] = [1.0, 1.0, 1.0, 1.0];
        colors[1] = [1.0, 1.0, 1.0, 1.0];
        Self {
            colors,
            color_times: [0, 65_535, 0, 0, 0, 0, 0, 0],
            alpha_times: [0, 65_535, 0, 0, 0, 0, 0, 0],
            mode: 0,
            color_space: -1,
            color_key_count: 2,
            alpha_key_count: 2,
        }
    }
}

/// One emission burst to write.
#[derive(Clone, Debug, PartialEq)]
pub struct BurstSpec {
    pub time: f32,
    pub count: CurveSpec,
    pub cycles: i32,
    pub interval: f32,
    pub probability: f32,
}

/// Writes one keyframe.
pub fn keyframe(w: &mut ObjectWriter, key: &Key) {
    w.f32(key.time)
        .f32(key.value)
        .f32(key.in_slope)
        .f32(key.out_slope)
        .i32(key.weighted_mode)
        .f32(key.in_weight)
        .f32(key.out_weight);
}

/// Writes an animation curve: the key count, the keys, then the wrap modes and rotation
/// order (2, 2, 4 in the data this reader was checked against).
pub fn curve(w: &mut ObjectWriter, keys: &[Key]) {
    w.i32(i32::try_from(keys.len()).unwrap());
    for key in keys {
        keyframe(w, key);
    }
    w.i32(2).i32(2).i32(4);
}

/// Writes a min-max curve from a [`CurveSpec`].
pub fn minmax_curve(w: &mut ObjectWriter, spec: &CurveSpec) {
    w.i32(spec.mode).f32(spec.scalar_max).f32(spec.scalar_min);
    curve(w, &spec.max_keys);
    curve(w, &spec.min_keys);
}

/// Writes a gradient from a [`GradientSpec`].
pub fn gradient(w: &mut ObjectWriter, spec: &GradientSpec) {
    for color in &spec.colors {
        w.floats(color);
    }
    for time in &spec.color_times {
        w.u16(*time);
    }
    for time in &spec.alpha_times {
        w.u16(*time);
    }
    w.u8(spec.mode)
        .u8(spec.color_space.cast_unsigned())
        .u8(spec.color_key_count)
        .u8(spec.alpha_key_count);
}

/// Writes a min-max gradient: mode, the constant maximum and minimum colours, then the two
/// gradients.
pub fn minmax_gradient(
    w: &mut ObjectWriter,
    mode: i32,
    max_color: [f32; 4],
    min_color: [f32; 4],
    max_gradient: &GradientSpec,
    min_gradient: &GradientSpec,
) {
    w.i32(mode).floats(&max_color).floats(&min_color);
    gradient(w, max_gradient);
    gradient(w, min_gradient);
}

/// Writes a burst list.
pub fn bursts(w: &mut ObjectWriter, list: &[BurstSpec]) {
    w.i32(i32::try_from(list.len()).unwrap());
    for burst in list {
        w.f32(burst.time);
        minmax_curve(w, &burst.count);
        w.i32(burst.cycles)
            .f32(burst.interval)
            .f32(burst.probability);
    }
}

/// Writes a reference list.
pub fn refs(w: &mut ObjectWriter, list: &[PPtr]) {
    w.pptrs(list).unwrap();
}

/// Writes a length-prefixed byte list, padded to four bytes.
pub fn byte_list(w: &mut ObjectWriter, bytes: &[u8]) {
    w.byte_array(bytes).unwrap();
}

/// Writes the fields every renderer starts with, with `materials` as the material list and
/// fixed distinct values for the rest. The expected values live in the test that uses it.
pub fn renderer_base(w: &mut ObjectWriter, materials: &[PPtr]) {
    w.pptr(PPtr {
        file_id: 0,
        path_id: 8,
    })
    .u8(1);
    // Twelve byte-sized settings, 1 through 12, then padding.
    w.bytes(&[1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12]).align();
    w.i16(-1).align().f32(0.25).u32(u32::MAX).i32(-3);
    w.u16(65_535)
        .u16(7)
        .floats(&[1.0, 1.0, 0.0, 0.0])
        .floats(&[2.0, 2.0, 0.5, 0.5]);
    w.pptrs(materials).unwrap();
    w.u16(1)
        .u16(2)
        .pptr(PPtr {
            file_id: 0,
            path_id: 11,
        })
        .pptr(PPtr {
            file_id: 0,
            path_id: 12,
        })
        .pptr(PPtr {
            file_id: 0,
            path_id: 13,
        })
        .align();
    w.i32(9).i16(-2).i16(5).i32(1);
}
