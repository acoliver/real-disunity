use std::{cell::RefCell, rc::Rc};
use worldrunner_render_gpu::submission::SubmissionAuthority;

use glam::Vec3;
use worldrunner_render_plan::{
    MAXIMUM_LOCAL_LIGHTS, SceneLocalLightKind, SceneLocalLightParts, SceneLocalLights,
};

use crate::geometry::{micro_to_unit, millimeter_to_meter, push_f32, push_vec3};

pub(crate) const BINDING: u32 = 10;
const BINS: u16 = 32;
const WORDS: usize = MAXIMUM_LOCAL_LIGHTS / 32;
const AXIS_WORDS: usize = BINS as usize * WORDS;
const HEADER_BYTES: usize = 32;
const RECORD_BYTES: usize = 64;
pub(crate) const BYTES: u64 =
    (HEADER_BYTES + 3 * AXIS_WORDS * 4 + MAXIMUM_LOCAL_LIGHTS * RECORD_BYTES) as u64;

pub(crate) fn zero_buffer(device: &wgpu::Device) -> wgpu::Buffer {
    device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("immutable zero local lights"),
        size: BYTES,
        usage: wgpu::BufferUsages::STORAGE,
        mapped_at_creation: false,
    })
}

/// CPU measurements for one packed local-light set.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct LocalLightFrameStatistics {
    pub submitted_records: usize,
    pub active_records: usize,
    pub dropped_zero_energy: usize,
    pub dropped_black: usize,
    pub dropped_zero_mask: usize,
    pub capacity_headroom: usize,
    pub bytes_repacked: usize,
    pub bytes_uploaded: usize,
}

impl LocalLightFrameStatistics {
    pub fn from_lights(lights: &SceneLocalLights, bytes_uploaded: usize) -> Self {
        let mut statistics = Self {
            submitted_records: lights.as_slice().len(),
            bytes_uploaded,
            ..Self::default()
        };
        for light in lights.as_slice() {
            let parts = light.parts();
            statistics.dropped_zero_energy += usize::from(parts.intensity_micro == 0);
            statistics.dropped_black += usize::from(parts.color.channels() == [0; 3]);
            statistics.dropped_zero_mask += usize::from(parts.layer_mask == 0);
            statistics.active_records += usize::from(Light::active(parts).is_some());
        }
        statistics.capacity_headroom = MAXIMUM_LOCAL_LIGHTS - statistics.active_records;
        statistics.bytes_repacked = if statistics.active_records == 0 {
            HEADER_BYTES
        } else {
            HEADER_BYTES + 3 * AXIS_WORDS * 4 + statistics.active_records * RECORD_BYTES
        };
        statistics
    }
}

pub(super) fn buffer(device: &wgpu::Device) -> wgpu::Buffer {
    device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("local light records and spatial bins"),
        size: BYTES,
        usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    })
}

#[derive(Debug, Default)]
struct SlotUpload {
    bytes: Option<Rc<[u8]>>,
}

#[derive(Debug)]
pub(super) struct PackedLights {
    bytes: Rc<[u8]>,
    authored: SceneLocalLights,
    uploaded: [Rc<RefCell<SlotUpload>>; 3],
}

impl PackedLights {
    pub(super) fn new(lights: &SceneLocalLights) -> Self {
        Self {
            bytes: pack(lights),
            authored: lights.clone(),
            uploaded: std::array::from_fn(|_| Rc::new(RefCell::new(SlotUpload::default()))),
        }
    }

    pub(super) fn statistics(&self, bytes_uploaded: usize) -> LocalLightFrameStatistics {
        LocalLightFrameStatistics::from_lights(&self.authored, bytes_uploaded)
    }

    pub(super) fn statistics_for_slot(&self, slot: usize) -> LocalLightFrameStatistics {
        self.statistics(if self.pending(slot) {
            self.bytes.len()
        } else {
            0
        })
    }

    fn pending(&self, slot: usize) -> bool {
        self.uploaded[slot]
            .borrow()
            .bytes
            .as_ref()
            .is_none_or(|bytes| !Rc::ptr_eq(bytes, &self.bytes))
    }

    pub(super) fn write(
        &self,
        authority: &SubmissionAuthority,
        slot: usize,
        buffer: &wgpu::Buffer,
    ) {
        if self.pending(slot) {
            authority.write_buffer(buffer, 0, &self.bytes);
            self.uploaded[slot].borrow_mut().bytes = Some(self.bytes.clone());
        }
    }

    pub(super) fn stage(
        &self,
        context: &mut worldrunner_render_post::PrepareContext<'_>,
        slot: usize,
        buffer: &wgpu::Buffer,
    ) {
        if self.pending(slot) {
            context.upload_buffer(buffer, 0, &self.bytes);
            let uploaded = &self.uploaded[slot];
            let submitted = uploaded.clone();
            let bytes = self.bytes.clone();
            crate::compositor::publication::stage(context, uploaded, move || {
                submitted.borrow_mut().bytes = Some(bytes);
            });
        }
    }

    pub(super) fn write_keys(
        &self,
    ) -> impl Iterator<Item = worldrunner_render_gpu::submission::capture::WriteKey> + '_ {
        self.uploaded
            .iter()
            .map(crate::compositor::publication::key)
    }
}

impl super::SceneGpu {
    /// Replaces direct local lighting without rebuilding any scene resources.
    /// The next frame that stages this scene uploads the replacement to its own slot.
    pub fn set_local_lights(&mut self, lights: &SceneLocalLights) {
        self.local_lights.bytes = pack(lights);
        self.local_lights.authored = lights.clone();
    }
}

struct Light {
    parts: SceneLocalLightParts,
    position: Vec3,
    range: f32,
    radiance: Vec3,
}

impl Light {
    fn active(parts: SceneLocalLightParts) -> Option<Self> {
        if parts.intensity_micro == 0 || parts.layer_mask == 0 || parts.color.channels() == [0; 3] {
            return None;
        }
        Some(Self {
            parts,
            position: Vec3::from_array(parts.position_millimeters.map(millimeter_to_meter)),
            range: crate::view::meters_scalar(parts.range_millimeters),
            radiance: Vec3::from_array(parts.color.channels().map(unit))
                * unit(parts.intensity_micro),
        })
    }

    fn encode(&self, bytes: &mut Vec<u8>) {
        let (direction, outer, inverse_span, angular) = match self.parts.kind {
            SceneLocalLightKind::Point => (Vec3::ZERO, 0.0, 0.0, 0.0),
            SceneLocalLightKind::Spot(cone) => {
                let [inner, outer] = cone.half_angles_millidegrees().map(cone_chord);
                (
                    crate::frame::direction_vector(cone.direction()),
                    outer,
                    1.0 / (outer - inner),
                    unit(cone.exponent_micro()),
                )
            }
        };
        for (vector, scalar) in [
            (self.position, self.range),
            (self.radiance, unit(self.parts.decay_micro)),
            (direction, outer),
        ] {
            push_vec3(bytes, vector);
            push_f32(bytes, scalar);
        }
        for value in [inverse_span, angular, unit(self.parts.specular_scale_micro)] {
            push_f32(bytes, value);
        }
        bytes.extend_from_slice(&self.parts.layer_mask.to_le_bytes());
    }
}

fn unit(micro: u32) -> f32 {
    micro_to_unit(i64::from(micro))
}

fn cone_chord(millidegrees: u32) -> f32 {
    2.0 * (crate::view::meters_scalar(millidegrees).to_radians() * 0.5).sin()
}

fn pack(lights: &SceneLocalLights) -> Rc<[u8]> {
    let active: Vec<_> = lights
        .as_slice()
        .iter()
        .filter_map(|light| Light::active(light.parts()))
        .collect();
    if active.is_empty() {
        return Rc::from([0; HEADER_BYTES]);
    }
    let (origin, max) = active.iter().fold(
        (Vec3::splat(f32::INFINITY), Vec3::splat(f32::NEG_INFINITY)),
        |(min, max), light| {
            (
                min.min(light.position - light.range),
                max.max(light.position + light.range),
            )
        },
    );
    let scale = f32::from(BINS) / (max - origin).max(Vec3::ONE);
    let mut bins = [[0u32; AXIS_WORDS]; 3];
    for (index, light) in active.iter().enumerate() {
        let low = (light.position - light.range - origin) * scale;
        let high = (light.position + light.range - origin) * scale;
        for axis in 0..3 {
            bin_light(&mut bins[axis], index, low[axis], high[axis]);
        }
    }
    let mut bytes =
        Vec::with_capacity(HEADER_BYTES + 3 * AXIS_WORDS * 4 + active.len() * RECORD_BYTES);
    push_vec3(&mut bytes, origin);
    let words = u32::try_from(active.len().div_ceil(32)).expect("bounded local light count");
    bytes.extend_from_slice(&words.to_le_bytes());
    push_vec3(&mut bytes, scale);
    bytes.extend_from_slice(&[0; 4]);
    bytes.extend(bins.into_iter().flatten().flat_map(u32::to_le_bytes));
    for light in &active {
        light.encode(&mut bytes);
    }
    bytes.into()
}

fn bin_light(bins: &mut [u32; AXIS_WORDS], index: usize, low: f32, high: f32) {
    for bin in 0..BINS {
        let start = f32::from(bin);
        // A guard bin on each side covers rounding at boundaries; the shader tests exact range.
        if (bin == 0 || start <= high + 1.0) && (bin == BINS - 1 || start + 2.0 >= low) {
            bins[usize::from(bin) * WORDS + index / 32] |= 1 << (index % 32);
        }
    }
}

#[cfg(test)]
mod tests;
