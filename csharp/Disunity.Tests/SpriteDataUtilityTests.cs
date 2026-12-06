using System.Text.Json;
using Disunity.Hosting;
using UnityEngine;
using UnityEngine.Sprites;
using UnityEngine.U2D;

/// <summary>The UVs, padding and minimum size of a sprite.</summary>
internal static class SpriteDataUtilityTests
{
    [ManagedTest("SpriteDataUtilityTests.Run", Library = LibraryUse.Before, InFullRun = true, Order = 96)]
    public static void Run()
    {
        DisunityHost.LoadWorld();
        try
        {
            WithBorder();
            Console.WriteLine("PASS: DataUtility gives the outer UV, the border-inset inner UV, zero padding and the border sums for a bordered sprite");
            WithoutBorder();
            Console.WriteLine("PASS: DataUtility gives equal inner and outer UV and a zero minimum size for a sprite without a border");
            Packed();
            Console.WriteLine("PASS: DataUtility reports the padding of a packed sprite and counts it toward the border");
            PackedAtlasCanvasQuad();
            Console.WriteLine("PASS: a rect-packed player sprite on a non-square BC7 atlas submits the packed UVs through CanvasRenderer");
            WithoutTexture();
            Console.WriteLine("PASS: DataUtility gives the unit UV and zero padding for a sprite without a texture");
            NullSprite();
            Console.WriteLine("PASS: DataUtility rejects a null sprite");
        }
        finally { DisunityHost.UnloadWorld(); }
    }

    private static void WithBorder()
    {
        var texture = new Texture2D(8, 4, TextureFormat.RGBA32, false);
        var sprite = Sprite.Create(texture, new Rect(2, 0, 4, 4), Vector2.zero, 100, 0, SpriteMeshType.FullRect, new Vector4(1, 1, 1, 1));
        Expect.Equal(new Vector4(0.25f, 0, 0.75f, 1), DataUtility.GetOuterUV(sprite), "outer UV");
        Expect.Equal(new Vector4(0.375f, 0.25f, 0.625f, 0.75f), DataUtility.GetInnerUV(sprite), "inner UV");
        Expect.Equal(Vector4.zero, DataUtility.GetPadding(sprite), "padding");
        Expect.Equal(new Vector2(2, 2), DataUtility.GetMinSize(sprite), "min size");
        var uneven = Sprite.Create(texture, new Rect(0, 0, 8, 4), Vector2.zero, 100, 0, SpriteMeshType.FullRect, new Vector4(2, 1, 0, 3));
        Expect.Equal(new Vector4(0.25f, 0.25f, 1, 0.25f), DataUtility.GetInnerUV(uneven), "inner UV with different borders");
        Expect.Equal(new Vector2(2, 4), DataUtility.GetMinSize(uneven), "min size with different borders");
    }

    private static void WithoutBorder()
    {
        var texture = new Texture2D(8, 4, TextureFormat.RGBA32, false);
        var sprite = Sprite.Create(texture, new Rect(4, 2, 4, 2), Vector2.zero);
        var outer = DataUtility.GetOuterUV(sprite);
        Expect.Equal(new Vector4(0.5f, 0.5f, 1, 1), outer, "outer UV");
        Expect.Equal(outer, DataUtility.GetInnerUV(sprite), "inner UV equals outer UV");
        Expect.Equal(Vector2.zero, DataUtility.GetMinSize(sprite), "min size");
    }

    private static void Packed()
    {
        var texture = new Texture2D(8, 8, TextureFormat.RGBA32, false);
        var details = new SpriteDetails(new Rect(0, 0, 8, 8), new Rect(1, 1, 6, 6), new Vector2(1, 1), new Vector4(2, 0, 0, 0), true);
        var sprite = DisunityHost.CreateSprite(texture, details, Vector2.zero, 100);
        Expect.Equal(new Vector4(1, 1, 1, 1), DataUtility.GetPadding(sprite), "padding");
        Expect.Equal(new Vector4(0.125f, 0.125f, 0.875f, 0.875f), DataUtility.GetOuterUV(sprite), "outer UV");
        Expect.Equal(new Vector4(0.25f, 0.125f, 0.875f, 0.875f), DataUtility.GetInnerUV(sprite), "inner UV counts padding toward the border");
    }

    private static void PackedAtlasCanvasQuad()
    {
        using var asset = JsonDocument.Parse("""
            {"name":"icon","rect":[0,0,12,12],"pivot":[0.5,0.5],"pixels_per_unit":16,"border":[0,0,0,0],
             "texture":{"$asset":0},"texture_rect":[8,36,12,10.5],"texture_rect_offset":[0,0],
             "packed":true,"packing_rotation":0,"mesh_type":1}
            """);
        var texture = new Texture2D(32, 64, TextureFormat.BC7, false);
        var planned = PlayerSprites.BuildSprite(asset.RootElement, _ => texture);
        var atlas = new SpriteAtlas("icons", "ui", false, [planned]);
        var sprite = atlas.GetSprite("icon")!;
        var uv = DataUtility.GetOuterUV(sprite);
        var expected = new Vector4(0.25f, 0.5625f, 0.625f, 0.7265625f);
        Expect.Equal(expected, uv, "packed outer UV");
        Expect.Equal(expected, DataUtility.GetInnerUV(sprite), "borderless packed inner UV");
        SubmitAtlasQuad(texture, sprite, uv);
    }

    private static void SubmitAtlasQuad(Texture2D texture, Sprite sprite, Vector4 uv)
    {
        var mesh = new Mesh();
        mesh.vertices = [new(0, 0, 0), new(0, 1, 0), new(1, 1, 0), new(1, 0, 0)];
        mesh.uv = [new(uv.x, uv.y), new(uv.x, uv.w), new(uv.z, uv.w), new(uv.z, uv.y)];
        mesh.triangles = [0, 1, 2, 2, 3, 0];
        var renderer = DisunityHost.CreateGameObject().AddComponent<CanvasRenderer>();
        renderer.SetMesh(mesh);
        renderer.SetTexture(sprite.texture);
        var (info, vertices) = CanvasRendererGraphicsTests.Read(renderer);
        Expect.Equal(4U, info.vertex_count, "submitted atlas quad vertex count");
        Expect.Equal(texture.RendererIdentity, info.texture, "submitted atlas identity");
        Expect.Sequence([new(0.25f, 0.5625f), new(0.25f, 0.7265625f), new(0.625f, 0.7265625f), new(0.625f, 0.5625f)],
            vertices.Select(vertex => new Vector2(vertex.u, vertex.v)), "submitted atlas quad UVs");
    }

    private static void WithoutTexture()
    {
        var sprite = DisunityHost.CreateSprite(1, 8, 8, new Rect(0, 0, 4, 4), new Vector2(0.5f, 0.5f));
        Expect.Equal(new Vector4(0, 0, 1, 1), DataUtility.GetOuterUV(sprite), "outer UV");
        Expect.Equal(new Vector4(0, 0, 1, 1), DataUtility.GetInnerUV(sprite), "inner UV");
        Expect.Equal(Vector4.zero, DataUtility.GetPadding(sprite), "padding");
        Expect.Equal(Vector2.zero, DataUtility.GetMinSize(sprite), "min size");
    }

    private static void NullSprite()
    {
        Expect.Throws<ArgumentNullException>(() => DataUtility.GetInnerUV(null!), "inner UV");
        Expect.Throws<ArgumentNullException>(() => DataUtility.GetOuterUV(null!), "outer UV");
        Expect.Throws<ArgumentNullException>(() => DataUtility.GetPadding(null!), "padding");
        Expect.Throws<ArgumentNullException>(() => DataUtility.GetMinSize(null!), "min size");
    }
}
