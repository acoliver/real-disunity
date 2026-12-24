use super::FrameConfig;
use super::FrameRenderer;
use crate::water::Water;
use crate::water::planning::{DepthWrites, DeviceCopies, SnapshotRequest};
use crate::water::snapshots::Snapshots;

fn held_request(bank: &Snapshots) -> SnapshotRequest {
    SnapshotRequest {
        color: false,
        depths: DepthWrites {
            linear: bank.linear_depth.is_some(),
            post_water: bank.post_water_depth.is_some(),
            before_alpha: bank.before_alpha.is_some(),
        },
        device: DeviceCopies {
            opaque: bank.device_depth.is_some(),
            post_water: bank.final_device_depth.is_some(),
        },
    }
}

pub(super) fn ensure_held(
    previous: &Snapshots,
    next: &mut Snapshots,
    device: &wgpu::Device,
    config: FrameConfig,
) {
    held_request(previous).ensure_depths(next, device, config);
}

pub(super) fn adopt_water_banks(
    renderer: &mut FrameRenderer,
    water: &Water,
    device: &wgpu::Device,
) {
    let config = renderer.targets().config();
    let mut banks = water.snapshots.clone();
    if let Some(old) = renderer.snapshots.as_ref() {
        for (next, previous) in banks.iter_mut().zip(old) {
            ensure_held(previous, next, device, config);
        }
    }
    renderer.snapshots = Some(banks);
}

/// The banks of a resized frame, each holding the depths it held before.
pub(super) fn resized_banks(
    banks: &[Snapshots; 3],
    device: &wgpu::Device,
    config: FrameConfig,
) -> [Snapshots; 3] {
    banks.each_ref().map(|bank| {
        let mut resized = bank.resized(device, config);
        ensure_held(bank, &mut resized, device, config);
        resized
    })
}
