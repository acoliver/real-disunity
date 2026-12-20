//! The one composition of a stored object context source into the text its vertex stage and
//! fragment siblings compile.

use super::layout::GeometryLayout;

/// A stored object context source, before any composition step: what `Description` keeps.
#[derive(Clone, Copy, Debug)]
pub(crate) struct ContextText<'a> {
    pub source: &'a str,
}

/// The text a context compiles for `geometry`, exactly as `Context::vertex` composes it
/// (`object/program.rs:495-507`): the decal channels the device `limits` admit, then the skin
/// rewrite for skinned geometry.
pub(crate) fn compose_object_source(
    context: ContextText<'_>,
    limits: &wgpu::Limits,
    geometry: GeometryLayout,
) -> String {
    let source = crate::draw::decals::shader_source(context.source, limits);
    if geometry.is_skinned() {
        super::skin_source::skinned_source(&source)
    } else {
        source.into_owned()
    }
}
