// SPDX-License-Identifier: MIT
// Test-only transcription of Hyllian's MIT `xbr-lv2.glsl` fragment shader
// (Copyright (C) 2011-2016 Hyllian; licence text in `xbr.rs`), with the
// defaults the shader compiles with: CORNER_C, SMOOTH_TIPS, small_details 0,
// XBR_EQ_THRESHOLD 15, XBR_LV2_COEFFICIENT 2. It is written from the GLSL in
// floating point, independently of the integer implementation, and is used
// only to check that implementation.
//
// Exact float comparisons are deliberate: they transcribe GLSL `notEqual`
// and the quantization of a rounded store.
#![allow(clippy::float_cmp)]

use super::*;

type V4 = [f64; 4];
type V3 = [f64; 3];

const RGBW: V3 = [14.352, 28.176, 5.472];
const AO: V4 = [1.0, -1.0, -1.0, 1.0];
const BO: V4 = [1.0, 1.0, -1.0, -1.0];
const CO: V4 = [1.5, 0.5, -0.5, 0.5];
const AX: V4 = [1.0, -1.0, -1.0, 1.0];
const BX: V4 = [0.5, 2.0, -0.5, -2.0];
const CX: V4 = [1.0, 1.0, -0.5, 0.0];
const AY: V4 = [1.0, -1.0, -1.0, 1.0];
const BY: V4 = [2.0, 0.5, -2.0, -0.5];
const CY: V4 = [2.0, 0.0, -1.0, 0.5];
const CI: f64 = 0.25;

fn v4(f: impl Fn(usize) -> f64) -> V4 {
    [f(0), f(1), f(2), f(3)]
}
fn dot(c: V3) -> f64 {
    c[0] * RGBW[0] + c[1] * RGBW[1] + c[2] * RGBW[2]
}
thread_local! {
    /// Set when a comparison falls within rounding distance of a tie, where
    /// float and exact arithmetic may legitimately decide differently.
    static NEAR_TIE: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

fn note_tie(a: f64, b: f64) {
    if (a - b).abs() <= 1e-9 * a.abs().max(b.abs()).max(1.0) {
        NEAR_TIE.with(|tie| tie.set(true));
    }
}

fn step(edge: f64, x: f64) -> f64 {
    note_tie(edge, x);
    if x < edge { 0.0 } else { 1.0 }
}
fn df(a: V4, b: V4) -> V4 {
    v4(|j| (a[j] - b[j]).abs())
}
fn diff(a: V4, b: V4) -> V4 {
    v4(|j| {
        if a[j] != b[j] {
            note_tie(a[j], b[j]);
        }
        if a[j] == b[j] { 0.0 } else { 1.0 }
    })
}
fn eq(a: V4, b: V4) -> V4 {
    v4(|j| step(df(a, b)[j], 15.0))
}
fn neq(a: V4, b: V4) -> V4 {
    v4(|j| 1.0 - eq(a, b)[j])
}
#[allow(clippy::too_many_arguments, clippy::many_single_char_names)]
fn wd(a: V4, b: V4, c: V4, d: V4, e: V4, f: V4, g: V4, h: V4) -> V4 {
    v4(|j| df(a, b)[j] + df(a, c)[j] + df(d, e)[j] + df(d, f)[j] + 4.0 * df(g, h)[j])
}
fn mix3(a: V3, b: V3, t: f64) -> V3 {
    [0, 1, 2].map(|k| a[k] * (1.0 - t) + b[k] * t)
}
fn c_df(a: V3, b: V3) -> f64 {
    (0..3).map(|k| (a[k] - b[k]).abs()).sum()
}
fn line(a: V4, b: V4, c: V4, delta: V4, ci: f64, fp: [f64; 2]) -> V4 {
    v4(|j| {
        ((a[j] * fp[1] + b[j] * fp[0] + delta[j] - c[j] - ci) / (2.0 * delta[j])).clamp(0.0, 1.0)
    })
}

/// The fragment shader at fractional position `fp` inside source texel `(sx, sy)`.
#[allow(
    clippy::many_single_char_names,
    clippy::similar_names,
    clippy::too_many_lines
)]
fn fragment(t: &impl Fn(i32, i32) -> V3, sx: i32, sy: i32, fp: [f64; 2], n: f64) -> V3 {
    let p = |dx, dy| t(sx + dx, sy + dy);
    let (a1, b1, c1) = (p(-1, -2), p(0, -2), p(1, -2));
    let (pa, pb, pc) = (p(-1, -1), p(0, -1), p(1, -1));
    let (pd, pe, pf) = (p(-1, 0), p(0, 0), p(1, 0));
    let (pg, ph, pi) = (p(-1, 1), p(0, 1), p(1, 1));
    let (g5, h5v, i5v) = (p(-1, 2), p(0, 2), p(1, 2));
    let (a0, d0, g0) = (p(-2, -1), p(-2, 0), p(-2, 1));
    let (c4, f4v, i4v) = (p(2, -1), p(2, 0), p(2, 1));

    let b = [dot(pb), dot(pd), dot(ph), dot(pf)];
    let c = [dot(pc), dot(pa), dot(pg), dot(pi)];
    let d = [b[1], b[2], b[3], b[0]];
    let e = [dot(pe); 4];
    let f = [b[3], b[0], b[1], b[2]];
    let g = [c[2], c[3], c[0], c[1]];
    let h = [b[2], b[3], b[0], b[1]];
    let i = [c[3], c[0], c[1], c[2]];
    let i4 = [dot(i4v), dot(c1), dot(a0), dot(g5)];
    let i5 = [dot(i5v), dot(c4), dot(a1), dot(g0)];
    let h5 = [dot(h5v), dot(f4v), dot(b1), dot(d0)];
    let f4 = [h5[1], h5[2], h5[3], h5[0]];

    let delta = [1.0 / n; 4];
    let delta_l = [0.5 / n, 1.0 / n, 0.5 / n, 1.0 / n];
    let delta_u = [delta_l[1], delta_l[0], delta_l[3], delta_l[2]];

    let irlv0 = v4(|j| diff(e, f)[j] * diff(e, h)[j]);
    let irlv1 = v4(|j| {
        irlv0[j]
            * (neq(f, b)[j] * neq(f, c)[j]
                + neq(h, d)[j] * neq(h, g)[j]
                + eq(e, i)[j] * (neq(f, f4)[j] * neq(f, i4)[j] + neq(h, h5)[j] * neq(h, i5)[j])
                + eq(e, g)[j]
                + eq(e, c)[j])
    });
    let irlv2l = v4(|j| diff(e, g)[j] * diff(d, g)[j]);
    let irlv2u = v4(|j| diff(e, c)[j] * diff(b, c)[j]);

    let fx45i = line(AO, BO, CO, delta, CI, fp);
    let fx45 = line(AO, BO, CO, delta, 0.0, fp);
    let fx30 = line(AX, BX, CX, delta_l, 0.0, fp);
    let fx60 = line(AY, BY, CY, delta_u, 0.0, fp);

    let wd1 = wd(e, c, g, i, h5, f4, h, f);
    let wd2 = wd(h, d, i5, f, i4, b, e, i);
    let edri = v4(|j| step(wd1[j], wd2[j]) * irlv0[j]);
    let edr = v4(|j| step(wd1[j] + 0.1, wd2[j]) * step(0.5, irlv1[j]));
    let edr_l = v4(|j| step(2.0 * df(f, g)[j], df(h, c)[j]) * irlv2l[j] * edr[j]);
    let edr_u = v4(|j| step(2.0 * df(h, c)[j], df(f, g)[j]) * irlv2u[j] * edr[j]);
    let px = v4(|j| step(df(e, f)[j], df(e, h)[j]));
    let maximos = v4(|j| {
        (edr_l[j] * fx30[j])
            .max(edr_u[j] * fx60[j])
            .max((edr[j] * fx45[j]).max(edri[j] * fx45i[j]))
    });

    let mut res1 = mix3(pe, mix3(ph, pf, px[0]), maximos[0]);
    res1 = mix3(res1, mix3(pb, pd, px[2]), maximos[2]);
    let mut res2 = mix3(pe, mix3(pf, pb, px[1]), maximos[1]);
    res2 = mix3(res2, mix3(pd, ph, px[3]), maximos[3]);
    mix3(res1, res2, step(c_df(pe, res1), c_df(pe, res2)))
}

/// Run the transcription over a whole image, quantizing as an `rgba8unorm`
/// store does (round to nearest). The second result marks output pixels
/// whose evaluation met a near-tie.
fn float_scale(source: &[u8], width: usize, height: usize, factor: u32) -> (Vec<u8>, Vec<bool>) {
    let (w, h) = (
        i32::try_from(width).unwrap(),
        i32::try_from(height).unwrap(),
    );
    let fetch = |x: i32, y: i32| {
        let at = (y.clamp(0, h - 1).unsigned_abs() as usize * width
            + x.clamp(0, w - 1).unsigned_abs() as usize)
            * 4;
        [0, 1, 2].map(|k| f64::from(source[at + k]) / 255.0)
    };
    let n = i32::try_from(factor).unwrap();
    let mut out = Vec::new();
    let mut ties = Vec::new();
    for oy in 0..h * n {
        for ox in 0..w * n {
            let fp = [ox % n, oy % n].map(|k| (f64::from(k) + 0.5) / f64::from(n));
            NEAR_TIE.with(|tie| tie.set(false));
            let rgb = fragment(&fetch, ox / n, oy / n, fp, f64::from(n));
            ties.push(NEAR_TIE.with(std::cell::Cell::get));
            for channel in rgb {
                let level = (channel * 255.0).round();
                out.push((0..=255u8).find(|&b| f64::from(b) == level).unwrap());
            }
            out.push(255);
        }
    }
    (out, ties)
}

fn image(width: usize, height: usize, seed: u64, palette_size: u64) -> Vec<u8> {
    let mut state = seed;
    let mut next = || {
        state = state
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        state >> 33
    };
    let palette: Vec<[u8; 3]> = (0..palette_size)
        .map(|_| {
            let [r, g, b, ..] = next().to_le_bytes();
            [r, g, b]
        })
        .collect();
    (0..width * height)
        .flat_map(|_| {
            let index = usize::try_from(next() % palette_size).unwrap();
            let [r, g, b] = palette[index];
            [r, g, b, 255]
        })
        .collect()
}

/// The integer implementation agrees with the float transcription of the
/// shader. A channel may differ by one level where the float result lands on
/// a rounding half. A larger difference is allowed only at a pixel whose
/// float evaluation met a near-tie, where the exact integers decide the tie
/// and floats may go either way; anywhere else it means a rule was
/// transcribed wrong.
#[test]
fn integer_xbr_matches_the_float_shader() {
    let mut report = Vec::new();
    let mut tie_pixels = 0;
    for (palette, seed) in [(2, 1), (3, 2), (6, 3), (64, 4)] {
        let (width, height) = (40, 30);
        let source = image(width, height, seed, palette);
        for factor in XBR_FACTORS {
            let exact = xbr_scale(&source, width, height, factor);
            let (float, ties) = float_scale(&source, width, height, factor);
            let mut over_one = 0;
            let mut one = 0;
            for ((a, b), tie) in exact.chunks_exact(4).zip(float.chunks_exact(4)).zip(&ties) {
                let worst = (0..3).map(|k| a[k].abs_diff(b[k])).max().unwrap_or(0);
                match (worst, tie) {
                    (0, _) => {}
                    (1, _) => one += 1,
                    (_, true) => tie_pixels += 1,
                    (_, false) => over_one += 1,
                }
            }
            report.push((palette, factor, one, over_one));
        }
    }
    let wrong: Vec<_> = report.iter().filter(|(.., over)| *over > 0).collect();
    assert!(wrong.is_empty(), "channels off by more than one: {wrong:?}");
    // Ties are rare; a large count would mean the tie excuse hides a defect.
    assert!(
        tie_pixels <= 20,
        "{tie_pixels} pixels differ by more at near-ties"
    );
    println!(
        "palette, factor, pixels off by one, by more without a tie: {report:?}; \
         pixels off by more at a near-tie: {tie_pixels}"
    );
}
