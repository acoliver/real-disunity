using Disunity.Hosting;
using Disunity.Native;

namespace UnityEngine;

/// <summary>What a <see cref="CanvasRenderer"/> hands to the native world to be drawn: the first sub-mesh of its mesh
/// and its texture: the renderer identity of a stored image, or the world id of a render texture.</summary>
public sealed partial class CanvasRenderer
{
    /// <summary>Sends the mesh's vertices (position, the four components of the first texture coordinate set, the four of
    /// the second, normal and color; a mesh without colors is white and missing normals or texture coordinates have zeros) and
    /// the triangle indices of sub-mesh 0, with its base vertex
    /// applied, to the native renderer. A null mesh, or one whose first sub-mesh is not a triangle list, sends no
    /// indices. The native side rejects indices past the vertices.</summary>
    private unsafe void SendGeometry(Mesh? mesh)
    {
        var data = mesh?.Snapshot();
        var count = data?.Positions.Length ?? 0;
        var vertices = new DisunityUiVertex[count];
        for (var i = 0; i < count; i++)
        {
            var position = data!.Positions[i];
            var color = data.Colors.Length == count ? data.Colors[i] : Color.white;
            var normal = data.Normals.Length == count ? data.Normals[i] : default;
            var uv0 = data.Uvs[0].Length == count ? data.Uvs[0][i] : default;
            var uv1 = data.Uvs[1].Length == count ? data.Uvs[1][i] : default;
            vertices[i] = new DisunityUiVertex
            {
                x = position.x, y = position.y, z = position.z, u = uv0.x, v = uv0.y, r = color.r, g = color.g, b = color.b, a = color.a,
                normal_x = normal.x, normal_y = normal.y, normal_z = normal.z,
                uv0_z = uv0.z, uv0_w = uv0.w, uv1_x = uv1.x, uv1_y = uv1.y, uv1_z = uv1.z, uv1_w = uv1.w,
            };
        }
        var indices = count == 0 ? [] : TriangleIndices(data!);
        fixed (DisunityUiVertex* vertexPointer = vertices)
        fixed (uint* indexPointer = indices)
            DisunityHost.ThrowIfError(NativeBindings.disunity_canvas_renderer_geometry_write(
                DisunityHost.WorldHandle, Handle, count == 0 ? null : vertexPointer, (uint)count, indices.Length == 0 ? null : indexPointer, (uint)indices.Length));
    }

    private static uint[] TriangleIndices(MeshData data)
    {
        if (data.SubMeshes.Length == 0 || data.SubMeshes[0].Topology != MeshTopology.Triangles) return [];
        var (indices, baseVertex, _) = data.SubMeshes[0];
        var result = new uint[indices.Length];
        for (var i = 0; i < indices.Length; i++) result[i] = unchecked((uint)(indices[i] + baseVertex));
        return result;
    }

    private const uint ImageTexture = 0, RenderTargetTexture = 1;

    /// <summary>Tells the native renderer which texture the quads sample. A <see cref="Texture2D"/> that has pixels
    /// gives its renderer identity, which stores its bytes for the host; a <see cref="RenderTexture"/> gives the id of
    /// its render texture in the world, which the host draws from whatever the cameras have written into it, and a
    /// destroyed one draws plain color; no texture draws plain color; any other texture (a cube, 3D or array texture,
    /// or one of no size) gives an identity with no texels, so the frame leaves its quads out. So does a one-texel
    /// alpha texture, the placeholder atlas of a dynamic font that has drawn no glyph (the engine's choice: it holds no
    /// glyph shape). So does a renderer whose first material writes no colour channel, with one exception: a material
    /// that writes stencil and whose shader the game supplies (it has a source and is not <c>UI/Default</c>) still
    /// submits its graphic. The engine draws the other shaders' graphics itself and reads neither the colour mask nor
    /// the stencil. An alpha texture drawn with a material that has a <c>_GradientScale</c> above one (a distance-field
    /// text material, whose scale is the atlas padding plus one) is marked as holding distance fields of spread scale
    /// minus one, so the renderer draws glyphs from it (the engine's choice).</summary>
    private void SendTexture(Texture? texture, Texture? authoredTexture)
    {
        var material = GetMaterial(0);
        if (texture is Texture2D { format: TextureFormat.Alpha8 } atlas && DistanceSpreadOf(material) is { } spread)
            atlas.MarkDistanceField(spread);
        var (identity, kind) = material is not null && HidesItsGraphic(material)
            ? (DisunityHost.UndrawnTextureIdentity(material), ImageTexture)
            : texture is Texture2D { width: 1, height: 1, format: TextureFormat.Alpha8 }
                ? (DisunityHost.UndrawnTextureIdentity(texture), ImageTexture)
                : SampledTexture(texture);
        // Only screen graphics use the mask and placeholder suppression above.
        var (authoredIdentity, authoredKind) = SampledTexture(authoredTexture);
        DisunityHost.ThrowIfError(NativeBindings.disunity_canvas_renderer_texture_write(
            DisunityHost.WorldHandle, Handle, identity, kind, authoredIdentity, authoredKind));
    }

    private static (ulong Identity, uint Kind) SampledTexture(Texture? texture) => texture switch
    {
        null => (0UL, ImageTexture),
        // A destroyed object is not null to a pattern, so the engine's own truth test decides.
        RenderTexture target => target ? (target.WorldId, RenderTargetTexture) : (0UL, ImageTexture),
        Texture2D { width: > 0, height: > 0 } plain => (plain.RendererIdentity, ImageTexture),
        _ => (DisunityHost.UndrawnTextureIdentity(texture), ImageTexture),
    };

    private static uint? DistanceSpreadOf(Material? material) =>
        material is not null && material.HasProperty("_GradientScale") && material.GetFloat("_GradientScale") is var scale && scale > 1f
            ? (uint)MathF.Round(scale - 1f)
            : null;

    private static bool HidesItsGraphic(Material material)
    {
        if (!material.HasProperty("_ColorMask") || material.GetInt("_ColorMask") != 0)
            return false;
        var writesStencil = material.HasProperty("_StencilOp") && material.GetInt("_StencilOp") != 0
            && material.HasProperty("_StencilWriteMask") && material.GetInt("_StencilWriteMask") != 0;
        // The rule of the native draws_natively: only a program the game supplies reads the stencil properties.
        var gameShader = material.shader is { SourceFile: not null, name: not "UI/Default" };
        return !(writesStencil && gameShader);
    }
}
