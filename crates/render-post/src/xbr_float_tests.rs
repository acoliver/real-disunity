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
fn float_equal(a: f64, b: f64) -> bool {
    matches!(a.partial_cmp(&b), Some(std::cmp::Ordering::Equal))
}

fn diff(a: V4, b: V4) -> V4 {
    v4(|j| {
        if !float_equal(a[j], b[j]) {
            note_tie(a[j], b[j]);
        }
        if float_equal(a[j], b[j]) { 0.0 } else { 1.0 }
    })
}
fn eq(a: V4, b: V4) -> V4 {
    v4(|j| step(df(a, b)[j], 15.0))
}
fn neq(a: V4, b: V4) -> V4 {
    v4(|j| 1.0 - eq(a, b)[j])
}
fn wd(values: [V4; 8]) -> V4 {
    v4(|j| {
        df(values[0], values[1])[j]
            + df(values[0], values[2])[j]
            + df(values[3], values[4])[j]
            + df(values[3], values[5])[j]
            + 4.0 * df(values[6], values[7])[j]
    })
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
fn fragment(t: &impl Fn(i32, i32) -> V3, sx: i32, sy: i32, fp: [f64; 2], n: f64) -> V3 {
    let p = |dx, dy| t(sx + dx, sy + dy);
    let (a1, b1, c1) = (p(-1, -2), p(0, -2), p(1, -2));
    let (pa, pb, pc) = (p(-1, -1), p(0, -1), p(1, -1));
    let (pd, pe, pf) = (p(-1, 0), p(0, 0), p(1, 0));
    let (pg, ph, pi) = (p(-1, 1), p(0, 1), p(1, 1));
    let (g5, h5v, i5v) = (p(-1, 2), p(0, 2), p(1, 2));
    let (a0, d0, g0) = (p(-2, -1), p(-2, 0), p(-2, 1));
    let (c4, f4v, i4v) = (p(2, -1), p(2, 0), p(2, 1));

    let lb = [dot(pb), dot(pd), dot(ph), dot(pf)];
    let lc = [dot(pc), dot(pa), dot(pg), dot(pi)];
    let ld = [lb[1], lb[2], lb[3], lb[0]];
    let le = [dot(pe); 4];
    let lf = [lb[3], lb[0], lb[1], lb[2]];
    let lg = [lc[2], lc[3], lc[0], lc[1]];
    let lh = [lb[2], lb[3], lb[0], lb[1]];
    let li = [lc[3], lc[0], lc[1], lc[2]];
    let i4 = [dot(i4v), dot(c1), dot(a0), dot(g5)];
    let i5 = [dot(i5v), dot(c4), dot(a1), dot(g0)];
    let h5 = [dot(h5v), dot(f4v), dot(b1), dot(d0)];
    let f4 = [h5[1], h5[2], h5[3], h5[0]];

    let delta = [1.0 / n; 4];
    let delta_l = [0.5 / n, 1.0 / n, 0.5 / n, 1.0 / n];
    let delta_u = [delta_l[1], delta_l[0], delta_l[3], delta_l[2]];

    let irlv0 = v4(|j| diff(le, lf)[j] * diff(le, lh)[j]);
    let irlv1 = v4(|j| {
        irlv0[j]
            * (neq(lf, lb)[j] * neq(lf, lc)[j]
                + neq(lh, ld)[j] * neq(lh, lg)[j]
                + eq(le, li)[j]
                    * (neq(lf, f4)[j] * neq(lf, i4)[j] + neq(lh, h5)[j] * neq(lh, i5)[j])
                + eq(le, lg)[j]
                + eq(le, lc)[j])
    });
    let irlv2_left = v4(|j| diff(le, lg)[j] * diff(ld, lg)[j]);
    let irlv2_up = v4(|j| diff(le, lc)[j] * diff(lb, lc)[j]);

    let fx45i = line(AO, BO, CO, delta, CI, fp);
    let fx45 = line(AO, BO, CO, delta, 0.0, fp);
    let fx30 = line(AX, BX, CX, delta_l, 0.0, fp);
    let fx60 = line(AY, BY, CY, delta_u, 0.0, fp);

    let wd1 = wd([le, lc, lg, li, h5, f4, lh, lf]);
    let wd2 = wd([lh, ld, i5, lf, i4, lb, le, li]);
    let edri = v4(|j| step(wd1[j], wd2[j]) * irlv0[j]);
    let edr = v4(|j| step(wd1[j] + 0.1, wd2[j]) * step(0.5, irlv1[j]));
    let edr_l = v4(|j| step(2.0 * df(lf, lg)[j], df(lh, lc)[j]) * irlv2_left[j] * edr[j]);
    let edr_u = v4(|j| step(2.0 * df(lh, lc)[j], df(lf, lg)[j]) * irlv2_up[j] * edr[j]);
    let px = v4(|j| step(df(le, lf)[j], df(le, lh)[j]));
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
                out.push(
                    (0..=255u8)
                        .find(|&b| float_equal(f64::from(b), level))
                        .unwrap(),
                );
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
