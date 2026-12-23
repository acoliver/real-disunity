//! The luminance meter on images whose bins are known: every pixel is counted exactly once
//! at sizes that are not multiples of the histogram tile. Positive overflow saturates to
//! 65504, NaN and negative channels count as zero, and exposure follows from the counted bins.
use super::{adaptive, buffer, chain, step};
use crate::*;

const SIZES: [[u32; 2]; 6] = [[1, 1], [7, 5], [31, 17], [33, 65], [97, 40], [1512, 807]];

#[derive(Clone, Copy, Debug)]
enum Image {
    /// Every pixel in bin 128.
    Uniform,
    /// Pixel n in bin n mod 256.
    Gradient,
    /// Pixel n in a pseudo-random bin.
    Hashed,
    /// Infinities, NaN, negative, extreme and single-channel pixels between gradient pixels.
    Special,
}
const IMAGES: [Image; 4] = [
    Image::Uniform,
    Image::Gradient,
    Image::Hashed,
    Image::Special,
];

fn meters() -> [AdaptiveExposure; 4] {
    let percentile = |adaptation| AdaptiveExposure {
        metering: ExposureMetering::InterpolatedPercentile(PercentileExposure {
            black_threshold: 0.005,
            percentile: 0.575,
            key_bias: 0.575_608_2,
            output_scale: 4.0,
            adaptation,
        }),
        log_range: [-10.0, 2.0],
        exposure_range: [0.000_01, 64.0],
        ..adaptive()
    };
    [
        adaptive(),
        percentile(ExposureAdaptation::Exposure),
        percentile(ExposureAdaptation::Luminance),
        percentile(ExposureAdaptation::Instantaneous),
    ]
}

/// log2 of the centre of `bin`, half a bin from either edge of the meter's binning.
fn center_log2(a: AdaptiveExposure, bin: u32) -> f32 {
    let [low, high] = a.log_range;
    let bin = f32::from(u16::try_from(bin).unwrap());
    match a.metering {
        ExposureMetering::TrimmedMean => low + (bin + 0.5) / 256.0 * (high - low),
        // Non-black bins are floor(t * 255 + 1); bin zero's centre lies below the range.
        ExposureMetering::InterpolatedPercentile(_) => low + (bin - 0.5) / 255.0 * (high - low),
    }
}

fn hash(n: u32) -> u32 {
    let state = n.wrapping_mul(747_796_405).wrapping_add(2_891_336_453);
    let word = ((state >> ((state >> 28) + 4)) ^ state).wrapping_mul(277_803_737);
    (word >> 22) ^ word
}

const WGSL_HASH: &str =
    "let s=n*747796405u+2891336453u; let w=((s>>((s>>28u)+4u))^s)*277803737u; let h=(w>>22u)^w;";

/// The fragment body painting `image` for meter `a` on a `width`-pixel-wide target.
fn body(image: Image, a: AdaptiveExposure, width: u32) -> String {
    let [low, high] = a.log_range;
    let (offset, scale) = match a.metering {
        ExposureMetering::TrimmedMean => (0.5, 256.0),
        ExposureMetering::InterpolatedPercentile(_) => (-0.5, 255.0),
    };
    let range = high - low;
    let center = format!("exp2(({low:?})+(f32(b)+({offset:?}))/{scale:?}*{range:?})");
    let prefix = format!(
        "let n=u32(p.x)+u32(p.y)*{width}u; let z=n&0u; {WGSL_HASH} let inf=bitcast<f32>(0x7f800000u|z); let nan=bitcast<f32>(0x7fc00000u|z);"
    );
    let bin = match image {
        Image::Uniform => "128u",
        Image::Gradient | Image::Special => "n%256u",
        Image::Hashed => "h%256u",
    };
    let mut pixel = format!("let b={bin}; let v={center}; var c=vec4<f32>(v,v,v,1.0);");
    if let Image::Special = image {
        pixel.push_str(
            "let k=n%8u; \
             if k==0u { c=vec4<f32>(inf,inf,inf,1.0); } \
             if k==1u { c=vec4<f32>(nan,nan,nan,1.0); } \
             if k==2u { c=vec4<f32>(-1.0,-2.0,-0.5,1.0); } \
             if k==3u { c=vec4<f32>(-inf,nan,v/0.0722,1.0); } \
             if k==4u { c=vec4<f32>(65504.0,65504.0,65504.0,1.0); } \
             if k==5u { let t=exp2(-24.0); c=vec4<f32>(t,t,t,1.0); } \
             if k==6u { c=vec4<f32>(v/0.2126,-inf,0.0,1.0); }",
        );
    }
    pixel.push_str(" return c;");
    format!("{prefix} {pixel}")
}

/// The bin of pixel `n` by the CPU references, from the luminance the image intends.
fn expected_bin(image: Image, a: AdaptiveExposure, n: u32) -> usize {
    let bin = match image {
        Image::Uniform => 128,
        Image::Gradient | Image::Special => n % 256,
        Image::Hashed => hash(n) % 256,
    };
    let v = center_log2(a, bin).exp2();
    let luminance = match (image, n % 8) {
        (Image::Special, 0 | 4) => 65504.0,
        (Image::Special, 1 | 2) => 0.0,
        (Image::Special, 5) => (-24.0_f32).exp2(),
        _ => v,
    };
    crate::exposure_policy::metering_bin(luminance, a)
}

struct Metered {
    bins: Vec<u32>,
    /// The exposure buffer: `value`, `initialized`, `luminance`, `luminance_initialized`.
    exposure: [u8; 16],
}

/// Meters `image` once on a fresh chain of `size`, then returns the bins and exposure.
fn meter(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    image: Image,
    a: AdaptiveExposure,
    size: [u32; 2],
) -> Metered {
    let c = chain(
        device,
        &HdrPostSettings {
            adaptive: Some(a),
            ..HdrPostSettings::default()
        },
        size,
    );
    step(device, queue, &c, 0, &body(image, a, size[0]), false);
    let raw = buffer(device, queue, &c.configured[0].resources.buffers[0]);
    let bins = raw
        .chunks_exact(4)
        .map(|b| u32::from_le_bytes(b.try_into().unwrap()))
        .collect();
    let raw = buffer(device, queue, c.factory().exposure_buffer(0).unwrap());
    Metered {
        bins,
        exposure: raw[..16].try_into().unwrap(),
    }
}

fn expected_exposure(bins: &[u32; 256], a: AdaptiveExposure) -> f64 {
    let target = target_exposure(bins, a);
    let adapts_exposure = match a.metering {
        ExposureMetering::TrimmedMean => true,
        ExposureMetering::InterpolatedPercentile(p) => p.adaptation == ExposureAdaptation::Exposure,
    };
    if adapts_exposure {
        // Fresh history starts at 1.0; the fixed step is 0.25 s.
        1.0 + (target - 1.0)
            * (1.0 - (-f64::from(a.speeds[usize::from(target < 1.0)]) * 0.25).exp())
    } else {
        target
    }
}

#[test]
fn gpu_meter_counts_every_pixel_once_and_exposes_from_its_bins() {
    let (device, queue) = crate::gpu_tests::gpu();
    for a in meters() {
        for image in IMAGES {
            for size in SIZES {
                let case = format!("{:?} {image:?} {size:?}", a.metering);
                let mut expected = [0u32; 256];
                for n in 0..size[0] * size[1] {
                    let bin = expected_bin(image, a, n);
                    if let Image::Gradient | Image::Hashed = image {
                        // The intended bins are their own CPU bins: a check on the fixture.
                        let intended = if let Image::Hashed = image {
                            hash(n)
                        } else {
                            n
                        } % 256;
                        let black = bin == 0
                            && matches!(a.metering, ExposureMetering::InterpolatedPercentile(_));
                        assert!(
                            black || bin == usize::try_from(intended).unwrap(),
                            "{case}: pixel {n}"
                        );
                    }
                    expected[bin] += 1;
                }
                let observed = meter(&device, &queue, image, a, size);
                assert_eq!(
                    observed.bins.iter().sum::<u32>(),
                    size[0] * size[1],
                    "{case}: pixels counted"
                );
                assert_eq!(observed.bins, expected, "{case}: bins");
                let value = f64::from(f32::from_le_bytes(
                    observed.exposure[..4].try_into().unwrap(),
                ));
                let reference = expected_exposure(&expected, a);
                assert!(
                    (value - reference).abs() <= reference * 1e-4,
                    "{case}: exposure {value} against {reference}"
                );
            }
        }
    }
}
