# Render texture depth/stencil requests

`DisunityRenderTexture.depth_stencil_format` occupies the former padding word at offset 60.
A nonzero value is the requested depth/stencil `GraphicsFormat`; zero leaves selection to the depth bit count or the texture’s own depth format.
Graphics snapshots and temporary allocation records carry the explicit format in wire revision 24.
