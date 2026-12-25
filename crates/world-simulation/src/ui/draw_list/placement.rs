//! Accumulated placement of the modifier stack: nested translate/scale composition,
//! hiding, and the transforms applied to quad corners and clip rectangles.
use super::{StackEntry, UiDrawList, UiError, UiPlacement, UiRect};
use glam::Vec2;

/// Accumulated placement of one stack entry, from the root down.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Placed {
    Visible { scale: Vec2, offset: Vec2 },
    Hidden,
}
impl Placed {
    pub(super) const IDENTITY: Self = Self::Visible {
        scale: Vec2::ONE,
        offset: Vec2::ZERO,
    };

    /// Places `child` inside `self`: scales multiply and the offset is `o1 + s1 * o2`.
    /// The child is validated even when a hidden ancestor absorbs it.
    pub(super) fn compose(self, child: UiPlacement) -> Result<Self, UiError> {
        let (scale, offset) = match child {
            UiPlacement::Hidden => return Ok(Self::Hidden),
            UiPlacement::Affine { scale, offset } => (scale, offset),
        };
        if !scale.is_finite() || scale.min_element() <= 0. || !offset.is_finite() {
            return Err(UiError::InvalidRect);
        }
        let Self::Visible {
            scale: outer_scale,
            offset: outer_offset,
        } = self
        else {
            return Ok(Self::Hidden);
        };
        let (scale, offset) = (outer_scale * scale, outer_offset + outer_scale * offset);
        // Overflow or underflow in a deep composition is as invalid as a bad input.
        if !scale.is_finite() || scale.min_element() <= 0. || !offset.is_finite() {
            return Err(UiError::InvalidRect);
        }
        Ok(Self::Visible { scale, offset })
    }
    pub(super) fn is_hidden(self) -> bool {
        self == Self::Hidden
    }
    pub(super) fn changes_scale(self) -> bool {
        matches!(self, Self::Visible { scale, .. } if scale != Vec2::ONE)
    }
    fn point(self, p: Vec2) -> Option<Vec2> {
        match self {
            Self::Visible { scale, offset } => Some(p * scale + offset),
            Self::Hidden => None,
        }
    }
    /// A hidden placement shows nothing, so its clips are empty.
    fn rect(self, rect: UiRect) -> UiRect {
        match self {
            Self::Visible { scale, offset } => UiRect {
                origin: rect.origin * scale + offset,
                size: rect.size * scale,
            },
            Self::Hidden => UiRect::default(),
        }
    }
}

impl UiDrawList<'_> {
    /// Places later draws and clips by `placement`, relative to the current entry,
    /// until the matching `pop_modifier`. Colour and alpha are inherited unchanged.
    /// Placements and colour modifiers share one stack and its depth limit.
    pub fn push_placement(&mut self, placement: UiPlacement) -> Result<(), UiError> {
        let current = self.top();
        let placement = current.placement.compose(placement)?;
        if self.stack.len() + 1 >= self.limits.max_stack_depth {
            return Err(UiError::StackLimit);
        }
        self.stack.push(StackEntry {
            placement,
            ..current
        });
        Ok(())
    }
    fn top(&self) -> StackEntry {
        self.stack.last().copied().unwrap_or(self.root_modifier)
    }
    pub(super) fn is_placement_hidden(&self) -> bool {
        self.top().placement.is_hidden()
    }
    /// Text effect sizes are screen pixels tied to the glyph raster, so they are
    /// refused rather than drawn at the wrong size under a scaling placement.
    pub(super) fn check_text_effect_placement(&self, has_effect: bool) -> Result<(), UiError> {
        if has_effect && self.top().placement.changes_scale() {
            return Err(UiError::PlacementTextEffect);
        }
        Ok(())
    }
    /// Draws skip hidden placements through `hidden` before building quads.
    pub(super) fn place_points(&self, points: [Vec2; 4]) -> Result<[Vec2; 4], UiError> {
        let placement = self.top().placement;
        let mut placed = [Vec2::ZERO; 4];
        for (index, point) in points.into_iter().enumerate() {
            placed[index] = placement.point(point).ok_or(UiError::InvalidRect)?;
        }
        Ok(placed)
    }
    /// Validates `rect`, then places it, since clips live in viewport pixels.
    pub(super) fn place_clip(&self, rect: UiRect) -> Result<UiRect, UiError> {
        rect.validate()?;
        let placed = self.top().placement.rect(rect);
        placed.validate()?;
        Ok(placed)
    }
}
