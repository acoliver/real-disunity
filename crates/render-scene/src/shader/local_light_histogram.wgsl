struct LocalLightHistogram {
    candidates: array<atomic<u32>, 257>,
    candidates_overflow: array<atomic<u32>, 257>,
    survivors: array<atomic<u32>, 257>,
    survivors_overflow: array<atomic<u32>, 257>,
}
@group(0) @binding(11) var<storage, read_write> local_light_histogram: LocalLightHistogram;

fn record_local_light_counts(candidates: u32, survivors: u32) {
    // Sticky flags let readback clamp each wrapped bin without a retry loop in the fragment stage.
    if atomicAdd(&local_light_histogram.candidates[candidates], 1u) == 0xffffffffu {
        atomicOr(&local_light_histogram.candidates_overflow[candidates], 1u);
    }
    if atomicAdd(&local_light_histogram.survivors[survivors], 1u) == 0xffffffffu {
        atomicOr(&local_light_histogram.survivors_overflow[survivors], 1u);
    }
}
