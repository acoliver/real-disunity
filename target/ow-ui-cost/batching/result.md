# UI scratch batching

## Change and tests

Consecutive runs with non-overlapping screen bounds share one scratch target bind, transparent clear, viewport and projection. Each run retains its own scissor and draw order. Run atlas regions are copied back after their shared pass. Any screen-bound overlap starts another batch.

- Red: `red.log`, the new counter/render test failed against baseline as expected: 8 copies and 4 scratch target binds for four fresh runs.
- Green: `green.log`, 688 offscreen tests passed. The test asserts 4 outbound copies, one scratch target bind and each run's atlas color.
- `cargo fmt --all --check`: passed.
- `ci-gpu-static`: exit 0.

## Radeon F60 timing and image comparison

Not measured in this run. No PassTimer instrumentation source or disposable instrumented archive was reconstructed, and no GPU timing job was submitted. There are no new timing values or F60 pixel comparison results to report. The requested disposable archive capture remains necessary before claiming measured performance or pixel parity.
