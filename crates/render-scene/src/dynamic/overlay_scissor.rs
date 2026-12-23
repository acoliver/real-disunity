/// The scissor rectangle of `clip`, a lower-left pixel rectangle, over a target of `size`: x,
/// y from the top, width and height. The clip is cut to the target, and a clip with nothing of the
/// target left in it, or no area, has no rectangle. Without a clip the rectangle is the target.
pub(super) fn scissor_rect(clip: Option<[u32; 4]>, size: [u32; 2]) -> Option<[u32; 4]> {
    let [x, y, width, height] = clip.unwrap_or([0, 0, size[0], size[1]]);
    let width = width.min(size[0].saturating_sub(x));
    let height = height.min(size[1].saturating_sub(y));
    if width == 0 || height == 0 {
        return None;
    }
    Some([x, size[1] - y - height, width, height])
}
