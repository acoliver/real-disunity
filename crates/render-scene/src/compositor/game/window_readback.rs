//! A small window of a declared target read back every frame, without allocating anything on
//! the GPU after the declaration.
//!
//! A game that needs the texels under a cursor (a 9 x 9 window of an id image, say) declares a
//! ring once with [`GameResources::declare_window_readback`]: the target, the largest window it
//! will ask for and a number of slots. The staging buffers of all the slots are created and
//! admitted against the device budget then, sized for the largest window, and held until the
//! store drops. Each frame the game asks for one window with [`GameResources::request_window`],
//! which claims a free slot, and takes the oldest answer with
//! [`GameResources::take_window_read_back`], which gives the slot back. The ring extends the
//! whole-level readbacks of this module's parent: the copy is queued and recorded after the
//! frame's passes in the same order as every other asked work, a frame that is cancelled asks
//! again for the next frame, and an answer is delivered once the frame that recorded the copy
//! has been submitted and completed and the host has polled the device.
//!
//! The only per-frame allocations are on the CPU: the mapping's channel and the delivered bytes.
//!
//! # Clamp rule
//!
//! A request names the window's top-left texel, which may lie outside the level (a window
//! centred on a texel at an edge starts at a negative column). The renderer moves it inside:
//! each axis of the origin is clamped to `0..=size - extent`, so the window keeps its extent and
//! lies wholly inside the level. For an odd window centred on a texel this clamps the centre to
//! `half..=size - 1 - half`. A window larger than the level is refused.
use super::{GameLevel, GameResourceError, GameResources, Work};
use crate::compositor::game::GameTargets;
use std::collections::VecDeque;
use worldrunner_render_gpu::census::{ResourceClass, Tracked};
use worldrunner_render_gpu::submission::Publications;
use worldrunner_render_post::contracts::AsyncReadback;
use worldrunner_render_program::runtime::ExternalHold;

/// The most slots a ring may have: windows in flight at once.
pub const MAX_WINDOW_SLOTS: u32 = 8;

/// The formats a window can be read in, which are the ones whose texels a game reads as ids or
/// depths: the bytes of each texel are delivered as the target holds them.
pub const WINDOW_FORMATS: &str =
    "Rgba8Unorm, Rgba8UnormSrgb, Rgba8Uint, R8Uint, R16Uint, R32Uint, R32Float";

handle!(
    /// A ring of window readbacks of one [`GameResources`].
    GameWindowReadback,
    "game window readback"
);

/// Why a window readback cannot be declared, asked for or delivered.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum WindowReadbackError {
    /// No target of the game's declarations has this name.
    #[error("the target {target} is not declared")]
    UndeclaredTarget { target: &'static str },
    /// The target's format is not one of [`WINDOW_FORMATS`].
    #[error("the target {target} is {format:?}; a window reads {WINDOW_FORMATS}")]
    UnsupportedFormat {
        target: &'static str,
        format: wgpu::TextureFormat,
    },
    /// The target was declared without `COPY_SRC`.
    #[error("the target {target} was not declared with COPY_SRC")]
    NotCopySource { target: &'static str },
    /// The target is multisampled, which cannot be copied.
    #[error("the target {target} is multisampled")]
    Multisampled { target: &'static str },
    /// The target changed format after the ring was declared.
    #[error("the target is {now:?}, but the ring was declared for {declared:?}")]
    FormatChanged {
        declared: wgpu::TextureFormat,
        now: wgpu::TextureFormat,
    },
    /// A ring needs one to [`MAX_WINDOW_SLOTS`] slots.
    #[error("a ring needs 1 to {MAX_WINDOW_SLOTS} slots, not {slots}")]
    Slots { slots: u32 },
    /// A window with no texels.
    #[error("a window of {extent:?} texels has none")]
    ZeroWindow { extent: [u32; 2] },
    /// A window beyond the largest the ring was declared for.
    #[error("a window of {extent:?} texels is larger than the ring's largest, {max:?}")]
    LargerThanRing { extent: [u32; 2], max: [u32; 2] },
    /// The staging of one slot would pass the device's largest buffer.
    #[error("a slot's staging of {bytes} bytes passes the device's largest buffer, {limit}")]
    BufferLimit { bytes: u64, limit: u64 },
    /// A mip or layer the target does not have.
    #[error("mip {mip}, layer {layer} is outside the target ({mips} mips, {layers} layers)")]
    LevelOutside {
        mip: u32,
        layer: u32,
        mips: u32,
        layers: u32,
    },
    /// A window larger than the level it is read from.
    #[error("a window of {extent:?} texels is larger than the level, {level:?}")]
    LargerThanLevel { extent: [u32; 2], level: [u32; 2] },
    /// Every slot of the ring holds a window not delivered yet.
    #[error("all {slots} slots of the ring are in flight")]
    RingFull { slots: usize },
    /// The copy could not be mapped or read.
    #[error("the window could not be delivered: {reason}")]
    Delivery { reason: String },
}

/// What a game declares to read windows of a target every frame.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct GameWindowDeclaration {
    /// The declared target, which needs `COPY_SRC` and one of [`WINDOW_FORMATS`].
    pub target: &'static str,
    /// The largest window, in texels, any request will ask for. Fixes the staging size.
    pub max_extent: [u32; 2],
    /// The windows that may be in flight at once, one to [`MAX_WINDOW_SLOTS`]: asked, and not
    /// taken yet.
    pub slots: u32,
}

/// One window asked of a ring.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct GameWindowRequest {
    /// The game's own number for this request (its frame or request generation), delivered back
    /// with the answer so the game can tell which request an answer belongs to, however many
    /// frames later it arrives.
    pub frame: u64,
    pub level: GameLevel,
    /// The window's top-left texel, from the level's top-left. Moved inside the level as the
    /// module's clamp rule says.
    pub origin: [i32; 2],
    /// The window's size in texels, within the ring's largest.
    pub extent: [u32; 2],
}

impl GameWindowRequest {
    /// A window of `extent` whose centre texel is `center`: `extent / 2` texels come before it,
    /// so an odd extent has `center` in the middle.
    #[must_use]
    pub fn centered(frame: u64, level: GameLevel, center: [i32; 2], extent: [u32; 2]) -> Self {
        let before = |axis: usize| {
            let half = i32::try_from(extent[axis] / 2).unwrap_or(i32::MAX);
            center[axis].saturating_sub(half)
        };
        Self {
            frame,
            level,
            origin: [before(0), before(1)],
            extent,
        }
    }
}

/// A window the GPU copied, as the target held it in the frame that recorded the copy.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GameWindowRead {
    /// The [`GameWindowRequest::frame`] of the request this answers.
    pub frame: u64,
    /// The window's top-left texel in the level, after clamping.
    pub origin: [u32; 2],
    pub extent: [u32; 2],
    pub format: wgpu::TextureFormat,
    /// The texels, rows tightly packed and the top row first.
    pub bytes: Vec<u8>,
}

impl GameWindowRead {
    /// The bytes of the texel at column `x` and row `y` of the window.
    ///
    /// # Panics
    /// When the texel is outside the window.
    #[must_use]
    pub fn texel(&self, x: u32, y: u32) -> &[u8] {
        assert!(x < self.extent[0] && y < self.extent[1], "texel outside");
        let width = self.extent[0] as usize;
        let size = self.bytes.len() / (width * self.extent[1] as usize);
        let start = (y as usize * width + x as usize) * size;
        &self.bytes[start..start + size]
    }
}

/// The bytes of one texel of a format a window reads.
fn texel_bytes(format: wgpu::TextureFormat) -> Option<u32> {
    use wgpu::TextureFormat as F;
    match format {
        F::R8Uint => Some(1),
        F::R16Uint => Some(2),
        F::R32Uint | F::R32Float | F::Rgba8Unorm | F::Rgba8UnormSrgb | F::Rgba8Uint => Some(4),
        _ => None,
    }
}

/// Bytes a row of `texels` takes in a staging buffer, which a texture-to-buffer copy needs to be
/// a multiple of the copy alignment.
fn padded_row(texels: u32, texel: u32) -> u32 {
    (texels * texel).next_multiple_of(wgpu::COPY_BYTES_PER_ROW_ALIGNMENT)
}

/// `origin` clamped so a window of `extent` lies inside a level of `level` texels.
///
/// `extent` must not be larger than `level` on either axis.
fn clamp_origin(origin: [i32; 2], extent: [u32; 2], level: [u32; 2]) -> [u32; 2] {
    let axis = |axis: usize| {
        let room = i64::from(level[axis]) - i64::from(extent[axis]);
        let clamped = i64::from(origin[axis]).clamp(0, room);
        u32::try_from(clamped).expect("a clamped origin is within the level")
    };
    [axis(0), axis(1)]
}

/// Moves the `rows` rows of `row` bytes each, which sit `padded` bytes apart, to sit `row`
/// bytes apart from the start of `bytes`, and drops what is left over.
fn unpad_rows(bytes: &mut Vec<u8>, row: usize, padded: usize, rows: usize) {
    for index in 1..rows {
        bytes.copy_within(index * padded..index * padded + row, index * row);
    }
    bytes.truncate(rows * row);
}

/// A window asked, with where it is copied from.
struct Request {
    frame: u64,
    texture: wgpu::Texture,
    level: GameLevel,
    /// Top-left texel and extent, inside the level.
    origin: [u32; 2],
    extent: [u32; 2],
}

enum SlotState {
    Free,
    Queued(Request),
    /// Copied in `frame`; queued again when the frame is cancelled.
    Recorded {
        request: Request,
        frame: Publications,
    },
    Mapping {
        request: Request,
        mapping: AsyncReadback,
    },
    Failed(String),
    /// Moved out while its next state is worked out.
    Taken,
}

struct Slot {
    buffer: Tracked<wgpu::Buffer>,
    state: SlotState,
}

/// The staging slots of one declared target.
pub(super) struct WindowRing {
    target: &'static str,
    format: wgpu::TextureFormat,
    texel: u32,
    max_extent: [u32; 2],
    slots: Vec<Slot>,
    /// The slots in flight, oldest first. Answers are delivered in this order.
    order: VecDeque<usize>,
    /// Keeps the staging counted in the factory's runtime ledger while the store lives.
    _hold: ExternalHold,
}

impl WindowRing {
    /// Checks `request` against the target as it is now and works out where it reads: the
    /// clamped origin and the extent.
    fn plan(
        &self,
        texture: &wgpu::Texture,
        request: &GameWindowRequest,
    ) -> Result<([u32; 2], [u32; 2]), WindowReadbackError> {
        if texture.format() != self.format {
            return Err(WindowReadbackError::FormatChanged {
                declared: self.format,
                now: texture.format(),
            });
        }
        let extent = request.extent;
        if extent[0] == 0 || extent[1] == 0 {
            return Err(WindowReadbackError::ZeroWindow { extent });
        }
        if extent[0] > self.max_extent[0] || extent[1] > self.max_extent[1] {
            return Err(WindowReadbackError::LargerThanRing {
                extent,
                max: self.max_extent,
            });
        }
        let GameLevel { layer, mip } = request.level;
        let layers = texture.depth_or_array_layers();
        if mip >= texture.mip_level_count() || layer >= layers {
            return Err(WindowReadbackError::LevelOutside {
                mip,
                layer,
                mips: texture.mip_level_count(),
                layers,
            });
        }
        let size = texture.size().mip_level_size(mip, texture.dimension());
        let level = [size.width, size.height];
        if extent[0] > level[0] || extent[1] > level[1] {
            return Err(WindowReadbackError::LargerThanLevel { extent, level });
        }
        Ok((clamp_origin(request.origin, extent, level), extent))
    }

    /// Takes a free slot for `request`, queued for the next frame that records work.
    fn claim(&mut self, request: Request) -> Result<usize, WindowReadbackError> {
        let free = self
            .slots
            .iter()
            .position(|slot| matches!(slot.state, SlotState::Free))
            .ok_or(WindowReadbackError::RingFull {
                slots: self.slots.len(),
            })?;
        self.slots[free].state = SlotState::Queued(request);
        self.order.push_back(free);
        Ok(free)
    }

    /// Queues the window of a cancelled frame again.
    pub(super) fn requeue(&mut self, slot: usize) {
        let state = &mut self.slots[slot].state;
        *state = match std::mem::replace(state, SlotState::Taken) {
            SlotState::Recorded { request, .. } => SlotState::Queued(request),
            other => other,
        };
    }

    /// Records the copy of slot `slot` into `encoder` and notes the frame that holds it.
    fn record(&mut self, encoder: &mut wgpu::CommandEncoder, frame: &Publications, slot: usize) {
        let texel = self.texel;
        let slot = &mut self.slots[slot];
        let SlotState::Queued(request) = std::mem::replace(&mut slot.state, SlotState::Taken)
        else {
            unreachable!("only a queued window is in the work queue")
        };
        let [x, y] = request.origin;
        let [width, height] = request.extent;
        encoder.copy_texture_to_buffer(
            wgpu::TexelCopyTextureInfo {
                texture: &request.texture,
                mip_level: request.level.mip,
                origin: wgpu::Origin3d {
                    x,
                    y,
                    z: request.level.layer,
                },
                aspect: wgpu::TextureAspect::All,
            },
            wgpu::TexelCopyBufferInfo {
                buffer: &slot.buffer,
                layout: wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(padded_row(width, texel)),
                    rows_per_image: Some(height),
                },
            },
            wgpu::Extent3d {
                width,
                height,
                depth_or_array_layers: 1,
            },
        );
        slot.state = SlotState::Recorded {
            request,
            frame: frame.clone(),
        };
    }

    /// Starts mapping every window whose frame has been submitted.
    fn begin_submitted(&mut self) {
        for &index in &self.order {
            let slot = &mut self.slots[index];
            let submitted = matches!(
                &slot.state,
                SlotState::Recorded { frame, .. } if frame.on_queue()
            );
            if submitted
                && let SlotState::Recorded { request, .. } =
                    std::mem::replace(&mut slot.state, SlotState::Taken)
            {
                slot.state = match AsyncReadback::begin(&slot.buffer) {
                    Ok(mapping) => SlotState::Mapping { request, mapping },
                    Err(error) => SlotState::Failed(error.to_string()),
                };
            }
        }
    }

    /// The oldest window in flight, when the GPU has completed its copy and the host has polled
    /// the device. Its slot is free again.
    fn take_oldest(&mut self) -> Result<Option<GameWindowRead>, WindowReadbackError> {
        self.begin_submitted();
        let Some(&oldest) = self.order.front() else {
            return Ok(None);
        };
        let (format, texel) = (self.format, self.texel);
        let slot = &mut self.slots[oldest];
        let delivery = |reason: String| WindowReadbackError::Delivery { reason };
        let outcome = match std::mem::replace(&mut slot.state, SlotState::Taken) {
            SlotState::Mapping {
                request,
                mut mapping,
            } => match mapping.try_read() {
                Ok(Some(bytes)) => Ok(Some(Self::answer(&request, bytes, format, texel))),
                Ok(None) => {
                    slot.state = SlotState::Mapping { request, mapping };
                    return Ok(None);
                }
                Err(error) => Err(delivery(error.to_string())),
            },
            SlotState::Failed(reason) => Err(delivery(reason)),
            waiting => {
                slot.state = waiting;
                return Ok(None);
            }
        };
        slot.state = SlotState::Free;
        self.order.pop_front();
        outcome
    }

    /// The window `request` asked, from the staged bytes of padded rows.
    fn answer(
        request: &Request,
        mut bytes: Vec<u8>,
        format: wgpu::TextureFormat,
        texel: u32,
    ) -> GameWindowRead {
        let [width, height] = request.extent;
        unpad_rows(
            &mut bytes,
            (width * texel) as usize,
            padded_row(width, texel) as usize,
            height as usize,
        );
        GameWindowRead {
            frame: request.frame,
            origin: request.origin,
            extent: request.extent,
            format,
            bytes,
        }
    }
}

impl GameResources {
    /// Declares a ring that reads windows of the target `declaration.target` of `targets`,
    /// creating the staging of every slot now: `slots` buffers, each sized for the largest
    /// window with rows padded to the copy alignment, admitted against the device budget
    /// with everything else the store holds and counted until the store drops. Nothing is
    /// admitted or created by a request after it.
    ///
    /// # Errors
    /// [`GameResourceError::Window`] for an undeclared target, one without `COPY_SRC`, a
    /// multisampled one, a format outside [`WINDOW_FORMATS`], a slot count outside one to
    /// [`MAX_WINDOW_SLOTS`], an empty largest window or one whose staging passes the device's
    /// largest buffer, and [`GameResourceError::Memory`] when the staging does not fit.
    pub fn declare_window_readback(
        &self,
        targets: &GameTargets,
        declaration: &GameWindowDeclaration,
    ) -> Result<GameWindowReadback, GameResourceError> {
        let target = declaration.target;
        let refuse = |error| GameResourceError::Window {
            label: target.to_owned(),
            error,
        };
        let texture = targets
            .texture(target)
            .map_err(|_| refuse(WindowReadbackError::UndeclaredTarget { target }))?;
        let format = texture.format();
        let texel = texel_bytes(format)
            .ok_or_else(|| refuse(WindowReadbackError::UnsupportedFormat { target, format }))?;
        if !texture.usage().contains(wgpu::TextureUsages::COPY_SRC) {
            return Err(refuse(WindowReadbackError::NotCopySource { target }));
        }
        if texture.sample_count() != 1 {
            return Err(refuse(WindowReadbackError::Multisampled { target }));
        }
        let max_extent = declaration.max_extent;
        if max_extent[0] == 0 || max_extent[1] == 0 {
            return Err(refuse(WindowReadbackError::ZeroWindow {
                extent: max_extent,
            }));
        }
        if !(1..=MAX_WINDOW_SLOTS).contains(&declaration.slots) {
            return Err(refuse(WindowReadbackError::Slots {
                slots: declaration.slots,
            }));
        }
        let slot_bytes = u64::from(padded_row(max_extent[0], texel)) * u64::from(max_extent[1]);
        let limit = self.device.limits().max_buffer_size;
        if slot_bytes > limit {
            return Err(refuse(WindowReadbackError::BufferLimit {
                bytes: slot_bytes,
                limit,
            }));
        }
        let hold = self.admit(target, slot_bytes * u64::from(declaration.slots))?;
        let mut slots = Vec::with_capacity(declaration.slots as usize);
        for _ in 0..declaration.slots {
            let buffer = self
                .authority
                .census()
                .create_buffer(
                    &self.device,
                    target,
                    ResourceClass::Staging,
                    &wgpu::BufferDescriptor {
                        label: Some(target),
                        size: slot_bytes,
                        usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST,
                        mapped_at_creation: false,
                    },
                )
                .map_err(GameResourceError::from)?;
            slots.push(Slot {
                buffer,
                state: SlotState::Free,
            });
        }
        let mut store = self.store.write();
        let windows = &mut store.work.windows;
        windows.push(WindowRing {
            target,
            format,
            texel,
            max_extent,
            slots,
            order: VecDeque::with_capacity(declaration.slots as usize),
            _hold: hold,
        });
        Ok(GameWindowReadback {
            store: self.id,
            index: u32::try_from(windows.len() - 1).expect("fewer than 2^32 window rings"),
        })
    }

    /// Asks for one window of the ring's target, to be copied after the passes of the frame
    /// being prepared, or of the next frame when none is, so it holds what that frame left. A
    /// route that submits the depth prefix ahead of the frame records it at the end of the
    /// prefix instead, as [`Self::read_back_target`] does. The window is moved inside the level
    /// as the module's clamp rule says; the answer carries the origin it was read at.
    ///
    /// # Errors
    /// [`GameResourceError::Foreign`] for another store's ring, and
    /// [`GameResourceError::Window`] for a target that is no longer declared or changed format,
    /// a zero window, one larger than the ring's largest or than the level, a mip or layer the
    /// target does not have, and [`WindowReadbackError::RingFull`] when every slot holds a
    /// window not taken yet.
    pub fn request_window(
        &self,
        ring: GameWindowReadback,
        targets: &GameTargets,
        request: &GameWindowRequest,
    ) -> Result<(), GameResourceError> {
        let index = self.slot(ring.store, ring.index, GameWindowReadback::KIND)?;
        let mut store = self.store.write();
        let work = &mut store.work;
        let window = work
            .windows
            .get_mut(index)
            .ok_or(GameResourceError::Foreign(GameWindowReadback::KIND))?;
        let target = window.target;
        let refuse = |error| GameResourceError::Window {
            label: target.to_owned(),
            error,
        };
        let texture = targets
            .texture(target)
            .map_err(|_| refuse(WindowReadbackError::UndeclaredTarget { target }))?;
        let (origin, extent) = window.plan(&texture, request).map_err(refuse)?;
        let slot = window
            .claim(Request {
                frame: request.frame,
                texture,
                level: request.level,
                origin,
                extent,
            })
            .map_err(refuse)?;
        work.queued.push(Work::Window {
            ring: ring.index,
            slot: u32::try_from(slot).expect("at most MAX_WINDOW_SLOTS slots"),
        });
        Ok(())
    }

    /// The oldest window asked of the ring and not taken, once the frame that recorded its copy
    /// has been submitted and completed on the GPU and the host has polled the device; `None`
    /// until then, and when nothing is in flight. Answers come in the order the windows were
    /// asked. Taking one frees its slot.
    ///
    /// # Errors
    /// [`GameResourceError::Foreign`] for another store's ring, and
    /// [`GameResourceError::Window`] with [`WindowReadbackError::Delivery`] when the copy could
    /// not be mapped or read; the slot is free again.
    pub fn take_window_read_back(
        &self,
        ring: GameWindowReadback,
    ) -> Result<Option<GameWindowRead>, GameResourceError> {
        let index = self.slot(ring.store, ring.index, GameWindowReadback::KIND)?;
        let mut store = self.store.write();
        let window = store
            .work
            .windows
            .get_mut(index)
            .ok_or(GameResourceError::Foreign(GameWindowReadback::KIND))?;
        let target = window.target;
        window
            .take_oldest()
            .map_err(|error| GameResourceError::Window {
                label: target.to_owned(),
                error,
            })
    }

    /// Records the copy of the window in slot `slot` of ring `ring` and returns its work.
    pub(super) fn record_window(
        &self,
        encoder: &mut wgpu::CommandEncoder,
        frame: &Publications,
        ring: u32,
        slot: u32,
    ) -> Work {
        let mut store = self.store.write();
        store.work.windows[ring as usize].record(encoder, frame, slot as usize);
        Work::Window { ring, slot }
    }
}

#[cfg(test)]
#[path = "window_readback_tests.rs"]
mod tests;
