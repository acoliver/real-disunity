using System.Text.Json;
using UnityEngine;
using UnityEngine.Experimental.Rendering;
using UnityEngine.Rendering;

namespace Disunity.Hosting;

/// <summary>Building a render texture of a plan, for resource plans and scene plans alike: <c>{"type": "RenderTexture",
/// "name", "width", "height", "depth_format", "color_format", "anti_aliasing", "mip_maps", "generate_mips", "dimension",
/// "filter_mode", "aniso_level", "wrap_u", "wrap_v", "wrap_w", "file", "path_id"}</c>. Plans that name the same <c>file</c> and
/// <c>path_id</c> meet one texture, so a scene camera draws into the texture a resource prefab's image shows. The registry
/// outlives worlds; unloading a world destroys its textures, and a destroyed entry is built again.</summary>
internal static class PlayerRenderTextures
{
    private static readonly Dictionary<(string File, long PathId), RenderTexture> Built = [];

    public static RenderTexture Build(JsonElement asset)
    {
        var key = (asset.Str("file"), asset.GetProperty("path_id").GetInt64());
        lock (Built)
        {
            if (Built.TryGetValue(key, out var known) && known) return known;
            return Built[key] = Create(asset);
        }
    }

    private static RenderTexture Create(JsonElement asset)
    {
        var descriptor = new RenderTextureDescriptor(asset.GetProperty("width").GetInt32(), asset.GetProperty("height").GetInt32(),
            (GraphicsFormat)asset.GetProperty("color_format").GetInt32(), (GraphicsFormat)asset.GetProperty("depth_format").GetInt32())
        {
            msaaSamples = asset.GetProperty("anti_aliasing").GetInt32(),
            useMipMap = asset.GetProperty("mip_maps").GetBoolean(),
            autoGenerateMips = asset.GetProperty("generate_mips").GetBoolean(),
            dimension = (TextureDimension)asset.GetProperty("dimension").GetInt32(),
        };
        return new RenderTexture(descriptor)
        {
            name = asset.Str("name"),
            filterMode = (FilterMode)asset.GetProperty("filter_mode").GetInt32(),
            wrapModeU = (TextureWrapMode)asset.GetProperty("wrap_u").GetInt32(),
            wrapModeV = (TextureWrapMode)asset.GetProperty("wrap_v").GetInt32(),
            wrapModeW = (TextureWrapMode)asset.GetProperty("wrap_w").GetInt32(),
            anisoLevel = asset.GetProperty("aniso_level").GetInt32(),
        };
    }
}
