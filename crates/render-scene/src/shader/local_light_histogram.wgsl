struct LocalLightHistogram {
    // The authored light cap is 256, so every possible count has its own bin.
    candidates: array<atomic<u32>, 257>,
    survivors: array<atomic<u32>, 257>,
}
@group(0) @binding(11) var<storage, read_write> local_light_histogram: LocalLightHistogram;

fn record_local_light_counts(candidates: u32, survivors: u32) {
    atomicAdd(&local_light_histogram.candidates[candidates], 1u);
    atomicAdd(&local_light_histogram.survivors[survivors], 1u);
}
