// SPDX-License-Identifier: MIT
//
// Hyllian's xBR-lv2 pixel-art upscaling.
//
// Copyright (C) 2011-2016 Hyllian - sergiogdb@gmail.com
//
// Permission is hereby granted, free of charge, to any person obtaining a copy
// of this software and associated documentation files (the "Software"), to deal
// in the Software without restriction, including without limitation the rights
// to use, copy, modify, merge, publish, distribute, sublicense, and/or sell
// copies of the Software, and to permit persons to whom the Software is
// furnished to do so, subject to the following conditions:
//
// The above copyright notice and this permission notice shall be included in
// all copies or substantial portions of the Software.
//
// THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
// IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
// FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE
// AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
// LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
// OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN
// THE SOFTWARE.

//! Integer-factor pixel-art upscaling with xBR-lv2 (corner rule C, smooth
//! tips, default thresholds), as a GPU compute service and a CPU function.
//!
//! The rules follow Hyllian's MIT `xbr-lv2` shader. Its float arithmetic is
//! carried out exactly in integers: luma is scaled by 255,000 (bytes times
//! the shader's weights times 1,000), and the per-output-pixel blend weights
//! are eighths because output pixels sit at `(k + 0.5) / factor` inside each
//! source texel. [`xbr_scale`] and `xbr.wgsl` share every operation, so the
//! GPU output equals the CPU output byte for byte. Source alpha is ignored
//! and the output is opaque.

use crate::{PostError, compute_pipeline};

/// Supported integer factors.
pub const XBR_FACTORS: std::ops::RangeInclusive<u32> = 2..=6;

/// Bytes of the uniform block (`Params` in `xbr.wgsl`).
pub const XBR_UNIFORM_BYTES: u64 = UNIFORM_LEN as u64;

const UNIFORM_LEN: usize = 16;

/// One upscale dispatch.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct XbrFrame {
    /// Source extent in texels; the destination is `factor` times larger.
    pub extent: [u32; 2],
    /// A factor in [`XBR_FACTORS`].
    pub factor: u32,
    /// True when the first stored row of both textures is the displayed bottom row.
    pub bottom_first: bool,
}

impl XbrFrame {
    /// Destination extent of this frame.
    pub fn output_extent(&self) -> [u32; 2] {
        [self.extent[0] * self.factor, self.extent[1] * self.factor]
    }
}

/// Persistent compute pipeline and bind-group layout. Build once per device;
/// bind a source and an `Rgba8Unorm` storage destination per target pair.
#[derive(Clone)]
pub struct XbrUpscale {
    pipeline: wgpu::ComputePipeline,
    layout: wgpu::BindGroupLayout,
}

impl XbrUpscale {
    pub fn new(device: &wgpu::Device) -> Self {
        let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("post xbr"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::COMPUTE,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: false },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 1,
                    visibility: wgpu::ShaderStages::COMPUTE,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 2,
                    visibility: wgpu::ShaderStages::COMPUTE,
                    ty: wgpu::BindingType::StorageTexture {
                        access: wgpu::StorageTextureAccess::WriteOnly,
                        format: wgpu::TextureFormat::Rgba8Unorm,
                        view_dimension: wgpu::TextureViewDimension::D2,
                    },
                    count: None,
                },
            ],
        });
        let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("post xbr"),
            source: wgpu::ShaderSource::Wgsl(include_str!("xbr.wgsl").into()),
        });
        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("post xbr"),
            bind_group_layouts: &[Some(&layout)],
            immediate_size: 0,
        });
        let pipeline = compute_pipeline(
            device,
            crate::ComputeDescriptor {
                label: Some("post xbr"),
                layout: &pipeline_layout,
                module: &module,
                entry: "upscale",
                constants: &[],
            },
        );
        Self { pipeline, layout }
    }

    pub fn pipeline(&self) -> &wgpu::ComputePipeline {
        &self.pipeline
    }

    /// Bind group for one source/destination pair.
    ///
    /// # Errors
    /// [`PostError::BufferSize`] when the uniform buffer is smaller than
    /// [`XBR_UNIFORM_BYTES`].
    pub fn bind_group(
        &self,
        device: &wgpu::Device,
        source: &wgpu::TextureView,
        uniform: &wgpu::Buffer,
        destination: &wgpu::TextureView,
    ) -> Result<wgpu::BindGroup, PostError> {
        if uniform.size() < XBR_UNIFORM_BYTES {
            return Err(PostError::BufferSize(uniform.size()));
        }
        Ok(device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("post xbr"),
            layout: &self.layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::TextureView(source),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: uniform.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: wgpu::BindingResource::TextureView(destination),
                },
            ],
        }))
    }

    /// Workgroup counts for `frame`: one invocation per destination texel.
    ///
    /// # Errors
    /// [`PostError::Dispatch`] for an empty extent or a factor outside
    /// [`XBR_FACTORS`].
    pub fn dispatch(frame: &XbrFrame) -> Result<[u32; 3], PostError> {
        let [w, h] = frame.extent;
        if w == 0 || h == 0 || !XBR_FACTORS.contains(&frame.factor) {
            return Err(PostError::Dispatch([w, h, frame.factor]));
        }
        let [ow, oh] = frame.output_extent();
        Ok([ow.div_ceil(8), oh.div_ceil(8), 1])
    }

    /// The uniform block for `frame`: extent, factor and row order as
    /// little-endian `u32` fields.
    pub fn uniform_bytes(frame: &XbrFrame) -> [u8; UNIFORM_LEN] {
        let fields = [
            frame.extent[0],
            frame.extent[1],
            frame.factor,
            u32::from(frame.bottom_first),
        ];
        let mut bytes = [0; UNIFORM_LEN];
        for (chunk, value) in bytes.chunks_exact_mut(4).zip(fields) {
            chunk.copy_from_slice(&value.to_le_bytes());
        }
        bytes
    }

    /// Records the upscale into `encoder`.
    ///
    /// # Errors
    /// See [`Self::dispatch`].
    pub fn record(
        &self,
        encoder: &mut wgpu::CommandEncoder,
        bind_group: &wgpu::BindGroup,
        frame: &XbrFrame,
    ) -> Result<(), PostError> {
        let [x, y, z] = Self::dispatch(frame)?;
        let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
            label: Some("post xbr"),
            timestamp_writes: None,
        });
        pass.set_pipeline(&self.pipeline);
        pass.set_bind_group(0, bind_group, &[]);
        pass.dispatch_workgroups(x, y, z);
        Ok(())
    }
}

/// Upscale top-first RGBA8 `source` of `width` x `height` by `factor`,
/// returning top-first opaque RGBA8. This is the same computation as the
/// GPU service.
///
/// # Panics
/// When `source` is not `width * height * 4` bytes, an extent is zero, or
/// `factor` is outside [`XBR_FACTORS`].
pub fn xbr_scale(source: &[u8], width: usize, height: usize, factor: u32) -> Vec<u8> {
    assert!(width > 0 && height > 0, "empty xBR source");
    assert_eq!(source.len(), width * height * 4, "xBR source size");
    assert!(
        XBR_FACTORS.contains(&factor),
        "unsupported xBR factor {factor}"
    );
    let n = factor.cast_signed();
    let fetch = |[x, y]: [usize; 2], [dx, dy]: [isize; 2]| {
        let x = x.saturating_add_signed(dx).min(width - 1);
        let y = y.saturating_add_signed(dy).min(height - 1);
        let at = (y * width + x) * 4;
        [
            i32::from(source[at]),
            i32::from(source[at + 1]),
            i32::from(source[at + 2]),
        ]
    };
    let mut out = Vec::with_capacity(source.len() * (factor * factor) as usize);
    for source_y in 0..height {
        for sub_y in 0..n {
            for source_x in 0..width {
                for sub_x in 0..n {
                    let rgb = xbr_texel(&fetch, [source_x, source_y], [sub_x, sub_y], n);
                    out.extend_from_slice(&[rgb[0], rgb[1], rgb[2], 255]);
                }
            }
        }
    }
    out
}

type Lanes = [i32; 4];

/// Luma weights times 1,000: 14.352, 28.176, 5.472.
const RGBW: [i32; 3] = [14352, 28176, 5472];
/// `XBR_EQ_THRESHOLD` 15.0 on the 255,000 luma scale.
const EQ_THRESHOLD: i32 = 3_825_000;
/// The shader's `0.1` edge margin on the 255,000 luma scale.
const EDGE_MARGIN: i32 = 25_500;
/// `XBR_LV2_COEFFICIENT`.
const LV2_COEFFICIENT: i32 = 2;

// Line coefficients doubled (A, B) and quadrupled (C) so they are integers.
const A2: Lanes = [2, -2, -2, 2];

struct Line {
    b2: Lanes,
    c4: Lanes,
    inverse: Lanes,
}

const LINE_45: Line = Line {
    b2: [2, 2, -2, -2],
    c4: [6, 2, -2, 2],
    inverse: [1; 4],
};
const LINE_30: Line = Line {
    b2: [1, 4, -1, -4],
    c4: [4, 4, -2, 0],
    inverse: [2, 1, 2, 1],
};
const LINE_60: Line = Line {
    b2: [4, 1, -4, -1],
    c4: [8, 0, -4, 2],
    inverse: [1, 2, 1, 2],
};

fn luma(c: [i32; 3]) -> i32 {
    c[0] * RGBW[0] + c[1] * RGBW[1] + c[2] * RGBW[2]
}

fn lanes(f: impl Fn(usize) -> i32) -> Lanes {
    [f(0), f(1), f(2), f(3)]
}

fn df(a: Lanes, b: Lanes) -> Lanes {
    lanes(|j| (a[j] - b[j]).abs())
}

fn diff(a: Lanes, b: Lanes) -> Lanes {
    lanes(|j| i32::from(a[j] != b[j]))
}

fn eq(a: Lanes, b: Lanes) -> Lanes {
    lanes(|j| i32::from((a[j] - b[j]).abs() <= EQ_THRESHOLD))
}

fn neq(a: Lanes, b: Lanes) -> Lanes {
    lanes(|j| 1 - eq(a, b)[j])
}

fn wd(near: [Lanes; 3], far: [Lanes; 3], edge: [Lanes; 2]) -> Lanes {
    lanes(|j| {
        df(near[0], near[1])[j]
            + df(near[0], near[2])[j]
            + df(far[0], far[1])[j]
            + df(far[0], far[2])[j]
            + 4 * df(edge[0], edge[1])[j]
    })
}

/// Blend weight in eighths for one line: `inv * (A2 a + B2 b) + 4 - inv * C4 n`.
fn weight(line: &Line, extra: i32, [y, x]: [i32; 2], factor: i32) -> Lanes {
    lanes(|j| {
        (line.inverse[j] * (A2[j] * y + line.b2[j] * x) + 4
            - line.inverse[j] * line.c4[j] * factor
            - extra)
            .clamp(0, 8)
    })
}

/// `mix(mix(e, x, m1 / 8), y, m2 / 8)`, scaled by 64.
fn blend(e: [i32; 3], x: [i32; 3], m1: i32, y: [i32; 3], m2: i32) -> [i32; 3] {
    [0, 1, 2].map(|k| (e[k] * (8 - m1) + x[k] * m1) * (8 - m2) + y[k] * 8 * m2)
}

/// The texels around one source texel, and their lumas along the four edge directions.
///
/// Fields keep the shader's single-letter neighbourhood names (`A`..`I`
/// around the centre `E`) so the two can be read side by side.
struct Neighbourhood {
    b: Lanes,
    c: Lanes,
    d: Lanes,
    e: Lanes,
    f: Lanes,
    g: Lanes,
    h: Lanes,
    i: Lanes,
    i4: Lanes,
    i5: Lanes,
    h5: Lanes,
    f4: Lanes,
    pb: [i32; 3],
    pd: [i32; 3],
    ph: [i32; 3],
    pf: [i32; 3],
    pe: [i32; 3],
}

impl Neighbourhood {
    fn new(fetch: &impl Fn([usize; 2], [isize; 2]) -> [i32; 3], [sx, sy]: [usize; 2]) -> Self {
        let p = |dx, dy| fetch([sx, sy], [dx, dy]);
        let (a1, b1, c1) = (p(-1, -2), p(0, -2), p(1, -2));
        let (pa, pb, pc) = (p(-1, -1), p(0, -1), p(1, -1));
        let (pd, pe, pf) = (p(-1, 0), p(0, 0), p(1, 0));
        let (pg, ph, pi) = (p(-1, 1), p(0, 1), p(1, 1));
        let (g5, h5c, i5c) = (p(-1, 2), p(0, 2), p(1, 2));
        let (a0, d0, g0) = (p(-2, -1), p(-2, 0), p(-2, 1));
        let (c4, f4c, i4c) = (p(2, -1), p(2, 0), p(2, 1));
        let b = [luma(pb), luma(pd), luma(ph), luma(pf)];
        let c = [luma(pc), luma(pa), luma(pg), luma(pi)];
        let h5 = [luma(h5c), luma(f4c), luma(b1), luma(d0)];
        Self {
            d: [b[1], b[2], b[3], b[0]],
            e: [luma(pe); 4],
            f: [b[3], b[0], b[1], b[2]],
            g: [c[2], c[3], c[0], c[1]],
            h: [b[2], b[3], b[0], b[1]],
            i: [c[3], c[0], c[1], c[2]],
            i4: [luma(i4c), luma(c1), luma(a0), luma(g5)],
            i5: [luma(i5c), luma(c4), luma(a1), luma(g0)],
            f4: [h5[1], h5[2], h5[3], h5[0]],
            b,
            c,
            h5,
            pb,
            pd,
            ph,
            pf,
            pe,
        }
    }

    fn colours(&self) -> [[i32; 3]; 5] {
        [self.pb, self.pd, self.ph, self.pf, self.pe]
    }
}

fn edge_rules(p: &Neighbourhood) -> [Lanes; 4] {
    let irlv0 = lanes(|j| diff(p.e, p.f)[j] * diff(p.e, p.h)[j]);
    let irlv1 = lanes(|j| {
        irlv0[j]
            * (neq(p.f, p.b)[j] * neq(p.f, p.c)[j]
                + neq(p.h, p.d)[j] * neq(p.h, p.g)[j]
                + eq(p.e, p.i)[j]
                    * (neq(p.f, p.f4)[j] * neq(p.f, p.i4)[j]
                        + neq(p.h, p.h5)[j] * neq(p.h, p.i5)[j])
                + eq(p.e, p.g)[j]
                + eq(p.e, p.c)[j])
    });
    [
        irlv0,
        irlv1,
        lanes(|j| diff(p.e, p.g)[j] * diff(p.d, p.g)[j]),
        lanes(|j| diff(p.e, p.c)[j] * diff(p.b, p.c)[j]),
    ]
}

fn line_weights([y, x]: [i32; 2], n: i32) -> [Lanes; 4] {
    [
        weight(&LINE_45, n, [y, x], n),
        weight(&LINE_45, 0, [y, x], n),
        weight(&LINE_30, 0, [y, x], n),
        weight(&LINE_60, 0, [y, x], n),
    ]
}

fn blend_candidates(p: &Neighbourhood, px: Lanes, maximos: Lanes) -> [u8; 3] {
    let [pb, pd, ph, pf, pe] = p.colours();
    let pick = |condition, zero, one| if condition == 1 { one } else { zero };
    let res1 = blend(
        pe,
        pick(px[0], ph, pf),
        maximos[0],
        pick(px[2], pb, pd),
        maximos[2],
    );
    let res2 = blend(
        pe,
        pick(px[1], pf, pb),
        maximos[1],
        pick(px[3], pd, ph),
        maximos[3],
    );
    let distance = |r: [i32; 3]| (0..3).map(|k| (pe[k] * 64 - r[k]).abs()).sum::<i32>();
    let result = if distance(res2) >= distance(res1) {
        res2
    } else {
        res1
    };
    result.map(|v| {
        // v is in 0..=255*64, so (v + 32) >> 6 is in 0..=255.
        ((v + 32) >> 6).to_le_bytes()[0]
    })
}

/// The output colour of sub-pixel `[kx, ky]` of source texel `[sx, sy]`.
fn xbr_texel(
    fetch: &impl Fn([usize; 2], [isize; 2]) -> [i32; 3],
    source: [usize; 2],
    [kx, ky]: [i32; 2],
    n: i32,
) -> [u8; 3] {
    let neighbourhood = Neighbourhood::new(fetch, source);
    let edge_rule_lanes = edge_rules(&neighbourhood);
    let line_weight_lanes = line_weights([2 * ky + 1, 2 * kx + 1], n);
    let wd1 = wd(
        [neighbourhood.e, neighbourhood.c, neighbourhood.g],
        [neighbourhood.i, neighbourhood.h5, neighbourhood.f4],
        [neighbourhood.h, neighbourhood.f],
    );
    let wd2 = wd(
        [neighbourhood.h, neighbourhood.d, neighbourhood.i5],
        [neighbourhood.f, neighbourhood.i4, neighbourhood.b],
        [neighbourhood.e, neighbourhood.i],
    );
    let edri = lanes(|j| i32::from(wd2[j] >= wd1[j]) * edge_rule_lanes[0][j]);
    let edr = lanes(|j| {
        i32::from(wd2[j] >= wd1[j] + EDGE_MARGIN) * i32::from(edge_rule_lanes[1][j] >= 1)
    });
    let edr_l = lanes(|j| {
        i32::from(
            df(neighbourhood.h, neighbourhood.c)[j]
                >= LV2_COEFFICIENT * df(neighbourhood.f, neighbourhood.g)[j],
        ) * edge_rule_lanes[2][j]
            * edr[j]
    });
    let edr_u = lanes(|j| {
        i32::from(
            df(neighbourhood.f, neighbourhood.g)[j]
                >= LV2_COEFFICIENT * df(neighbourhood.h, neighbourhood.c)[j],
        ) * edge_rule_lanes[3][j]
            * edr[j]
    });
    let px = lanes(|j| {
        i32::from(
            df(neighbourhood.e, neighbourhood.h)[j] >= df(neighbourhood.e, neighbourhood.f)[j],
        )
    });
    let maximos = lanes(|j| {
        (line_weight_lanes[2][j] * edr_l[j])
            .max(line_weight_lanes[3][j] * edr_u[j])
            .max((line_weight_lanes[1][j] * edr[j]).max(line_weight_lanes[0][j] * edri[j]))
    });
    blend_candidates(&neighbourhood, px, maximos)
}

#[cfg(test)]
#[path = "xbr_gpu_tests.rs"]
mod gpu_tests;

#[cfg(test)]
#[path = "xbr_float_tests.rs"]
mod float_tests;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn xbr_shader_is_valid() {
        let module = naga::front::wgsl::parse_str(include_str!("xbr.wgsl")).unwrap();
        naga::valid::Validator::new(
            naga::valid::ValidationFlags::all(),
            naga::valid::Capabilities::all(),
        )
        .validate(&module)
        .unwrap();
    }

    /// The eighth-weights equal the shader's float expressions at every
    /// sub-pixel centre for the supported factors.
    #[test]
    fn integer_weights_equal_the_float_rules() {
        let (ao, bo, co) = (
            [1.0, -1.0, -1.0, 1.0],
            [1.0, 1.0, -1.0, -1.0],
            [1.5, 0.5, -0.5, 0.5],
        );
        let (bx, cx) = ([0.5, 2.0, -0.5, -2.0], [1.0, 1.0, -0.5, 0.0]);
        let (by, cy) = ([2.0, 0.5, -2.0, -0.5], [2.0, 0.0, -1.0, 0.5]);
        for n in XBR_FACTORS {
            let nf = f64::from(n);
            let delta = [1.0 / nf; 4];
            let delta_l = [0.5 / nf, 1.0 / nf, 0.5 / nf, 1.0 / nf];
            let delta_u = [delta_l[1], delta_l[0], delta_l[3], delta_l[2]];
            let ni = i32::try_from(n).unwrap();
            for ky in 0..ni {
                for kx in 0..ni {
                    let (fy, fxp) = ((f64::from(ky) + 0.5) / nf, (f64::from(kx) + 0.5) / nf);
                    let float = |a: [f64; 4], b: [f64; 4], c: [f64; 4], dl: [f64; 4], ci: f64| {
                        lanes(|j| {
                            let v = ((a[j] * fy + b[j] * fxp + dl[j] - c[j] - ci) / (2.0 * dl[j]))
                                .clamp(0.0, 1.0);
                            let eighths = v * 8.0;
                            (0..=8)
                                .find(|&w| (f64::from(w) - eighths).abs() < 1e-9)
                                .unwrap_or_else(|| panic!("{eighths} is not a whole eighth"))
                        })
                    };
                    let (ya, xb, n) = (2 * ky + 1, 2 * kx + 1, ni);
                    assert_eq!(
                        weight(&LINE_45, 0, [ya, xb], n),
                        float(ao, bo, co, delta, 0.0)
                    );
                    assert_eq!(
                        weight(&LINE_45, n, [ya, xb], n),
                        float(ao, bo, co, delta, 0.25)
                    );
                    assert_eq!(
                        weight(&LINE_30, 0, [ya, xb], n),
                        float(ao, bx, cx, delta_l, 0.0)
                    );
                    assert_eq!(
                        weight(&LINE_60, 0, [ya, xb], n),
                        float(ao, by, cy, delta_u, 0.0)
                    );
                }
            }
        }
    }

    #[test]
    fn flat_images_scale_to_flat_images() {
        let source = [10, 200, 30, 255].repeat(5 * 4);
        let scaled = xbr_scale(&source, 5, 4, 3);
        assert_eq!(scaled, [10, 200, 30, 255].repeat(15 * 12));
    }

    /// A diagonal step is smoothed: the 2x result contains colours between
    /// the two inputs, unlike nearest-neighbour.
    #[test]
    fn diagonal_edges_are_blended() {
        let (dark, light) = ([0u8, 0, 0, 255], [255u8, 255, 255, 255]);
        let source: Vec<u8> = (0..8)
            .flat_map(|y| (0..8).map(move |x| if x > y { light } else { dark }))
            .flatten()
            .collect();
        let scaled = xbr_scale(&source, 8, 8, 4);
        assert!(scaled.chunks_exact(4).any(|p| p[0] != 0 && p[0] != 255));
    }

    #[test]
    fn dispatch_rejects_empty_extents_and_unsupported_factors() {
        let frame = XbrFrame {
            extent: [320, 240],
            factor: 3,
            bottom_first: true,
        };
        assert_eq!(XbrUpscale::dispatch(&frame).unwrap(), [120, 90, 1]);
        assert_eq!(frame.output_extent(), [960, 720]);
        for factor in [0, 1, 7] {
            assert!(XbrUpscale::dispatch(&XbrFrame { factor, ..frame }).is_err());
        }
        assert!(
            XbrUpscale::dispatch(&XbrFrame {
                extent: [0, 240],
                ..frame
            })
            .is_err()
        );
    }
}
