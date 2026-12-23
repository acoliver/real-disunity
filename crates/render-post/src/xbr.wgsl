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
//
// xBR-lv2 (corner rule C, smooth tips, default thresholds) in exact integer
// arithmetic; see `xbr.rs`, whose `xbr_texel` this mirrors operation for
// operation. One invocation writes one destination texel.

struct Params {
    // Source extent in texels.
    extent: vec2<u32>,
    // Integer scale factor.
    factor: u32,
    // Non-zero when the first stored row of both textures is the displayed
    // bottom row; rows are flipped on load and store.
    bottom_first: u32,
}

@group(0) @binding(0) var source: texture_2d<f32>;
@group(0) @binding(1) var<uniform> params: Params;
@group(0) @binding(2) var destination: texture_storage_2d<rgba8unorm, write>;

const EQ_THRESHOLD: i32 = 3825000;
const EDGE_MARGIN: i32 = 25500;
const LV2_COEFFICIENT: i32 = 2;

const A2 = vec4<i32>(2, -2, -2, 2);
const B2_45 = vec4<i32>(2, 2, -2, -2);
const C4_45 = vec4<i32>(6, 2, -2, 2);
const B2_30 = vec4<i32>(1, 4, -1, -4);
const C4_30 = vec4<i32>(4, 4, -2, 0);
const INV_30 = vec4<i32>(2, 1, 2, 1);
const B2_60 = vec4<i32>(4, 1, -4, -1);
const C4_60 = vec4<i32>(8, 0, -4, 2);
const INV_60 = vec4<i32>(1, 2, 1, 2);

var<private> sx: i32;
var<private> sy: i32;

// Clamped source texel as integer bytes.
fn p(dx: i32, dy: i32) -> vec3<i32> {
    let w = i32(params.extent.x);
    let h = i32(params.extent.y);
    let x = clamp(sx + dx, 0, w - 1);
    var y = clamp(sy + dy, 0, h - 1);
    if params.bottom_first != 0u {
        y = h - 1 - y;
    }
    let c = textureLoad(source, vec2<i32>(x, y), 0);
    return vec3<i32>(round(clamp(c.rgb, vec3<f32>(0.0), vec3<f32>(1.0)) * 255.0));
}

fn luma(c: vec3<i32>) -> i32 {
    return c.r * 14352 + c.g * 28176 + c.b * 5472;
}

fn df(a: vec4<i32>, b: vec4<i32>) -> vec4<i32> {
    return abs(a - b);
}

fn flag(c: vec4<bool>) -> vec4<i32> {
    return select(vec4<i32>(0), vec4<i32>(1), c);
}

fn diff(a: vec4<i32>, b: vec4<i32>) -> vec4<i32> {
    return flag(a != b);
}

fn eq(a: vec4<i32>, b: vec4<i32>) -> vec4<i32> {
    return flag(abs(a - b) <= vec4<i32>(EQ_THRESHOLD));
}

fn neq(a: vec4<i32>, b: vec4<i32>) -> vec4<i32> {
    return vec4<i32>(1) - eq(a, b);
}

fn wd(
    a: vec4<i32>, b: vec4<i32>, c: vec4<i32>, d: vec4<i32>,
    e: vec4<i32>, f: vec4<i32>, g: vec4<i32>, h: vec4<i32>,
) -> vec4<i32> {
    return df(a, b) + df(a, c) + df(d, e) + df(d, f) + 4 * df(g, h);
}

// Blend weight in eighths: inv * (A2 a + B2 b) + 4 - inv * C4 n - extra.
fn weight(b2: vec4<i32>, c4: vec4<i32>, inv: vec4<i32>, extra: i32, a: i32, b: i32, n: i32) -> vec4<i32> {
    return clamp(
        inv * (A2 * a + b2 * b) + vec4<i32>(4) - inv * c4 * n - vec4<i32>(extra),
        vec4<i32>(0),
        vec4<i32>(8),
    );
}

fn pick(px: i32, zero: vec3<i32>, one: vec3<i32>) -> vec3<i32> {
    return select(zero, one, px == 1);
}

// mix(mix(E, x, m1 / 8), y, m2 / 8), scaled by 64.
fn blend(e: vec3<i32>, x: vec3<i32>, m1: i32, y: vec3<i32>, m2: i32) -> vec3<i32> {
    let first = e * (8 - m1) + x * m1;
    return first * (8 - m2) + y * 8 * m2;
}

fn distance(e: vec3<i32>, r: vec3<i32>) -> i32 {
    let d = abs(e * 64 - r);
    return d.r + d.g + d.b;
}

@compute @workgroup_size(8, 8, 1)
fn upscale(@builtin(global_invocation_id) id: vec3<u32>) {
    let n = params.factor;
    let out_extent = params.extent * n;
    if id.x >= out_extent.x || id.y >= out_extent.y {
        return;
    }
    sx = i32(id.x / n);
    sy = i32(id.y / n);
    let kx = i32(id.x % n);
    let ky = i32(id.y % n);

    let a1 = p(-1, -2);
    let b1 = p(0, -2);
    let c1 = p(1, -2);
    let pa = p(-1, -1);
    let pb = p(0, -1);
    let pc = p(1, -1);
    let pd = p(-1, 0);
    let pe = p(0, 0);
    let pf = p(1, 0);
    let pg = p(-1, 1);
    let ph = p(0, 1);
    let pi = p(1, 1);
    let g5 = p(-1, 2);
    let h5c = p(0, 2);
    let i5c = p(1, 2);
    let a0 = p(-2, -1);
    let d0 = p(-2, 0);
    let g0 = p(-2, 1);
    let c4 = p(2, -1);
    let f4c = p(2, 0);
    let i4c = p(2, 1);

    let b = vec4<i32>(luma(pb), luma(pd), luma(ph), luma(pf));
    let c = vec4<i32>(luma(pc), luma(pa), luma(pg), luma(pi));
    let d = b.yzwx;
    let e = vec4<i32>(luma(pe));
    let f = b.wxyz;
    let g = c.zwxy;
    let h = b.zwxy;
    let i = c.wxyz;
    let i4 = vec4<i32>(luma(i4c), luma(c1), luma(a0), luma(g5));
    let i5 = vec4<i32>(luma(i5c), luma(c4), luma(a1), luma(g0));
    let h5 = vec4<i32>(luma(h5c), luma(f4c), luma(b1), luma(d0));
    let f4 = h5.yzwx;

    let irlv0 = diff(e, f) * diff(e, h);
    let irlv1 = irlv0 * (neq(f, b) * neq(f, c)
        + neq(h, d) * neq(h, g)
        + eq(e, i) * (neq(f, f4) * neq(f, i4) + neq(h, h5) * neq(h, i5))
        + eq(e, g)
        + eq(e, c));
    let irlv2l = diff(e, g) * diff(d, g);
    let irlv2u = diff(e, c) * diff(b, c);

    let ni = i32(n);
    let ya = 2 * ky + 1;
    let xb = 2 * kx + 1;
    let fx45i = weight(B2_45, C4_45, vec4<i32>(1), ni, ya, xb, ni);
    let fx45 = weight(B2_45, C4_45, vec4<i32>(1), 0, ya, xb, ni);
    let fx30 = weight(B2_30, C4_30, INV_30, 0, ya, xb, ni);
    let fx60 = weight(B2_60, C4_60, INV_60, 0, ya, xb, ni);

    let wd1 = wd(e, c, g, i, h5, f4, h, f);
    let wd2 = wd(h, d, i5, f, i4, b, e, i);
    let edri = flag(wd2 >= wd1) * irlv0;
    let edr = flag(wd2 >= wd1 + vec4<i32>(EDGE_MARGIN)) * flag(irlv1 >= vec4<i32>(1));
    let edr_l = flag(df(h, c) >= LV2_COEFFICIENT * df(f, g)) * irlv2l * edr;
    let edr_u = flag(df(f, g) >= LV2_COEFFICIENT * df(h, c)) * irlv2u * edr;
    let px = flag(df(e, h) >= df(e, f));
    let maximos = max(max(fx30 * edr_l, fx60 * edr_u), max(fx45 * edr, fx45i * edri));

    let res1 = blend(pe, pick(px.x, ph, pf), maximos.x, pick(px.z, pb, pd), maximos.z);
    let res2 = blend(pe, pick(px.y, pf, pb), maximos.y, pick(px.w, pd, ph), maximos.w);
    let res = select(res1, res2, distance(pe, res2) >= distance(pe, res1));
    let rgb = vec3<f32>((res + vec3<i32>(32)) >> vec3<u32>(6u)) / 255.0;

    var out_y = id.y;
    if params.bottom_first != 0u {
        out_y = out_extent.y - 1u - id.y;
    }
    textureStore(destination, vec2<u32>(id.x, out_y), vec4<f32>(rgb, 1.0));
}
