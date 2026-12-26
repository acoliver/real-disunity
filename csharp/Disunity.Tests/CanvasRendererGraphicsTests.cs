using Disunity.Hosting;
using Disunity.Native;
using UnityEngine;
using static GraphicsTestSupport;
using EngineObject = UnityEngine.Object;

/// <summary>A CanvasRenderer sends its mesh's first sub-mesh and its texture's renderer identity to the native world.</summary>
internal static class CanvasRendererGraphicsTests
{
    [ManagedTest("CanvasRendererGraphicsTests.Run", Library = LibraryUse.Before, InFullRun = true, Order = 183)]
    public static void Run()
    {
        DisunityHost.LoadWorld();
        try
        {
            SetMeshSendsTheVertices();
            Console.WriteLine("PASS: CanvasRenderer.SetMesh sends positions, first uvs, colors and the triangles of sub-mesh 0");
            SetMeshSendsEveryTextureCoordinateComponent();
            Console.WriteLine("PASS: CanvasRenderer.SetMesh sends the four components of the first uv set and of the second, zeros for a mesh without a second");
            NullAndClearDropTheGeometry();
            Console.WriteLine("PASS: CanvasRenderer.SetMesh(null) and Clear drop the native geometry");
            TexturesGiveTheirIdentity();
            Console.WriteLine("PASS: CanvasRenderer.SetTexture and SetMaterial record the renderer identity of a Texture2D");
            ARenderTextureIsSentAsATargetWithItsWorldId();
            ADestroyedRenderTextureDrawsPlainColour();
            AMaterialThatWritesNoColourHidesARenderTexture();
            ATexture3DIsStillUndrawn();
            Console.WriteLine("PASS: a CanvasRenderer over a RenderTexture is sent as a target with its world id; a destroyed one, a hiding material and a 3D texture are not");
            APlaceholderGlyphAtlasHasNoTexelsToDraw();
            Console.WriteLine("PASS: a CanvasRenderer drawing a one-texel alpha texture (an unfilled dynamic font atlas) gets an identity with no texels");
            AMaterialThatWritesNoColourHidesTheQuads();
            AStencilWritingMaterialThatWritesNoColourKeepsItsTextureIdentity();
            AStencilMaskIsSubmittedWhenItsShaderReadsTheStencil();
            ADistanceFieldMaterialMarksItsAtlas();
            Console.WriteLine("PASS: a CanvasRenderer whose material writes no colour (a hidden mask graphic) gets an identity with no texels");
        }
        finally { DisunityHost.UnloadWorld(); }
    }

    private static CanvasRenderer NewRenderer() => DisunityHost.CreateGameObject().AddComponent<CanvasRenderer>();

    internal static unsafe (DisunityUiGraphicInfo Info, DisunityUiVertex[] Vertices) Read(CanvasRenderer renderer)
    {
        var info = new DisunityUiGraphicInfo();
        DisunityHost.ThrowIfError(NativeBindings.disunity_canvas_renderer_geometry_read(DisunityHost.WorldHandle, renderer.Handle, &info, null, 0));
        var vertices = new DisunityUiVertex[info.vertex_count];
        fixed (DisunityUiVertex* pointer = vertices)
            DisunityHost.ThrowIfError(NativeBindings.disunity_canvas_renderer_geometry_read(DisunityHost.WorldHandle, renderer.Handle, &info, pointer, info.vertex_count));
        return (info, vertices);
    }

    private static Mesh QuadMesh()
    {
        var mesh = new Mesh();
        mesh.vertices = [new Vector3(-1, -2, 0), new Vector3(-1, 2, 0), new Vector3(1, 2, 0), new Vector3(1, -2, 0)];
        mesh.uv = [new Vector2(0, 0.25f), new Vector2(0, 1), new Vector2(0.5f, 1), new Vector2(0.5f, 0.25f)];
        mesh.colors = [Color.red, Color.green, Color.blue, new Color(1, 1, 1, 0.5f)];
        mesh.triangles = [0, 1, 2, 2, 3, 0];
        return mesh;
    }

    private static void SetMeshSendsTheVertices()
    {
        var renderer = NewRenderer();
        renderer.SetMesh(QuadMesh());
        var (info, vertices) = Read(renderer);
        Ensure(info.vertex_count == 4 && info.index_count == 6, $"four vertices and six indices, got {info.vertex_count} and {info.index_count}");
        Ensure(vertices[1].x == -1 && vertices[1].y == 2 && vertices[2].u == 0.5f && vertices[2].v == 1f, "position and uv0 are sent");
        Ensure(vertices[0].r == 1 && vertices[0].g == 0 && vertices[1].g == 1 && vertices[3].a == 0.5f, "colors are sent");
        var bare = new Mesh();
        bare.vertices = [new Vector3(0, 0, 0), new Vector3(1, 0, 0), new Vector3(0, 1, 0)];
        bare.triangles = [0, 1, 2];
        renderer.SetMesh(bare);
        var (bareInfo, bareVertices) = Read(renderer);
        Ensure(bareInfo.index_count == 3 && bareVertices[1].r == 1 && bareVertices[1].g == 1 && bareVertices[1].b == 1 && bareVertices[1].a == 1, "a mesh without colors is white");
        Ensure(bareVertices[2].u == 0 && bareVertices[2].v == 0, "a mesh without uvs has zeros");
        var shifted = new Mesh();
        shifted.vertices = [new Vector3(0, 0, 0), new Vector3(1, 0, 0), new Vector3(0, 1, 0), new Vector3(2, 2, 0)];
        shifted.SetTriangles(new[] { 0, 1, 2 }, 0, true, 1);
        renderer.SetMesh(shifted);
        Ensure(Read(renderer).Info.index_count == 3, "an offset sub-mesh sends its indices with the base vertex applied");
        var lines = new Mesh();
        lines.vertices = [new Vector3(0, 0, 0), new Vector3(1, 0, 0)];
        lines.SetIndices(new[] { 0, 1 }, MeshTopology.Lines, 0);
        renderer.SetMesh(lines);
        var (lineInfo, _) = Read(renderer);
        Ensure(lineInfo.vertex_count == 2 && lineInfo.index_count == 0, "a mesh that is not a triangle list sends no indices");
    }

    private static void SetMeshSendsEveryTextureCoordinateComponent()
    {
        var renderer = NewRenderer();
        var mesh = QuadMesh();
        mesh.SetUVs(0, new[] { new Vector4(0, 0.25f, 0.5f, 0.35f), new Vector4(0, 1, 0.6f, 0.45f), new Vector4(0.5f, 1, 0.7f, 0.55f), new Vector4(0.5f, 0.25f, 0.8f, 0.65f) });
        mesh.SetUVs(1, new[] { new Vector4(1, 2, 3, 4), new Vector4(5, 6, 7, 8), new Vector4(9, 10, 11, 12), new Vector4(13, 14, 15, 16) });
        renderer.SetMesh(mesh);
        var (_, vertices) = Read(renderer);
        Ensure(vertices[2].u == 0.5f && vertices[2].v == 1f && vertices[2].uv0_z == 0.7f && vertices[2].uv0_w == 0.55f, "the third and fourth components of the first uv set are sent");
        Ensure(vertices[0].uv0_z == 0.5f && vertices[3].uv0_w == 0.65f, "each vertex keeps its own components of the first uv set");
        Ensure(vertices[0].uv1_x == 1 && vertices[0].uv1_y == 2 && vertices[0].uv1_z == 3 && vertices[0].uv1_w == 4, "the four components of the second uv set are sent");
        Ensure(vertices[3].uv1_x == 13 && vertices[3].uv1_w == 16 && vertices[1].uv1_z == 7, "each vertex keeps its own second uv set");
        renderer.SetMesh(QuadMesh());
        var (_, plain) = Read(renderer);
        Ensure(plain[2].uv0_z == 0 && plain[2].uv0_w == 0 && plain[2].uv1_x == 0 && plain[2].uv1_y == 0 && plain[2].uv1_z == 0 && plain[2].uv1_w == 0, "a mesh with two-component uvs and no second set has zeros");
    }

    private static void NullAndClearDropTheGeometry()
    {
        var renderer = NewRenderer();
        renderer.SetMesh(QuadMesh());
        renderer.SetMesh(null);
        Ensure(Read(renderer).Info.vertex_count == 0, "a null mesh clears the geometry");
        renderer.SetMesh(QuadMesh());
        var texture = new Texture2D(2, 2);
        renderer.SetTexture(texture);
        renderer.Clear();
        var (info, _) = Read(renderer);
        Ensure(info.vertex_count == 0 && info.texture == texture.RendererIdentity, "Clear drops the geometry and keeps the drawing texture");
        renderer.SetMesh(QuadMesh());
        Ensure(Read(renderer).Info.texture == texture.RendererIdentity && Read(renderer).Info.vertex_count == 4,
            "a mesh sent after Clear draws with the texture set before it");
    }

    private static void TexturesGiveTheirIdentity()
    {
        var renderer = NewRenderer();
        var texture = new Texture2D(2, 2);
        renderer.SetTexture(texture);
        Ensure(Read(renderer).Info.texture == texture.RendererIdentity, "a Texture2D records its renderer identity");
        renderer.SetTexture(null);
        Ensure(Read(renderer).Info.texture == 0, "no texture draws plain color");
        var empty = new Texture2D(0, 0);
        renderer.SetTexture(empty);
        var undrawn = Read(renderer).Info.texture;
        Ensure(undrawn >= DisunityHost.FirstPlayerTextureIdentity && DisunityHost.PlayerTexture(undrawn) is null,
            "a texture of no size gets an identity with no texels, so its quads are left out");
        var material = new Material(Material.SpriteUnlit);
        var fromMaterial = new Texture2D(4, 4);
        material.mainTexture = fromMaterial;
        renderer.SetMaterial(material, null);
        Ensure(Read(renderer).Info.texture == fromMaterial.RendererIdentity, "with no texture the material's main texture is drawn");
        var given = new Texture2D(2, 4);
        renderer.SetMaterial(material, given);
        Ensure(Read(renderer).Info.texture == given.RendererIdentity, "a given texture wins over the material's");
    }

    private const uint ImageKind = 0, TargetKind = 1;

    private static void ARenderTextureIsSentAsATargetWithItsWorldId()
    {
        var renderer = NewRenderer();
        var stored = new RenderTexture(4, 4, 0);
        renderer.SetTexture(stored);
        var held = Read(renderer).Info;
        Ensure(held.texture_kind == TargetKind && held.texture == stored.WorldId, "a render texture is sent as a target with the id the world holds");
        renderer.SetTexture(null);
        var plain = Read(renderer).Info;
        Ensure(plain.texture == 0 && plain.texture_kind == ImageKind, "no texture draws plain colour, as an image kind");
        renderer.SetTexture(stored);
        Ensure(Read(renderer).Info.texture == stored.WorldId, "a render texture keeps its id");
        var material = new Material(Material.SpriteUnlit);
        material.mainTexture = stored;
        renderer.SetTexture(null);
        renderer.SetMaterial(material, null);
        var fromMaterial = Read(renderer).Info;
        Ensure(fromMaterial.texture_kind == TargetKind && fromMaterial.texture == stored.WorldId, "the material's render texture is drawn when no texture is given");
        EngineObject.DestroyImmediate(stored);
    }

    private static void ADestroyedRenderTextureDrawsPlainColour()
    {
        var renderer = NewRenderer();
        var stored = new RenderTexture(4, 4, 0);
        var material = new Material(Material.SpriteUnlit);
        material.mainTexture = stored;
        renderer.SetMaterial(material, null);
        Ensure(Read(renderer).Info.texture_kind == TargetKind, "the material's render texture is drawn while it lives");
        EngineObject.DestroyImmediate(stored);
        renderer.SetMaterial(material, null);
        var held = Read(renderer).Info;
        Ensure(held.texture == 0 && held.texture_kind == ImageKind, "a destroyed render texture draws plain colour");
    }

    private static void AMaterialThatWritesNoColourHidesARenderTexture()
    {
        var renderer = NewRenderer();
        var hidden = new Material(Canvas.GetDefaultCanvasMaterial());
        hidden.SetInt("_ColorMask", 0);
        renderer.materialCount = 1;
        renderer.SetMaterial(hidden, 0);
        var stored = new RenderTexture(4, 4, 0);
        renderer.SetTexture(stored);
        var held = Read(renderer).Info;
        Ensure(held.texture_kind == ImageKind && held.texture >= DisunityHost.FirstPlayerTextureIdentity && DisunityHost.PlayerTexture(held.texture) is null,
            "a render texture drawn through a material with colour mask 0 is left out");
        EngineObject.DestroyImmediate(stored);
    }

    private static void ATexture3DIsStillUndrawn()
    {
        var renderer = NewRenderer();
        var volume = new Texture3D(2, 2, 2, TextureFormat.RGBA32, false);
        renderer.SetTexture(volume);
        var held = Read(renderer).Info;
        Ensure(held.texture_kind == ImageKind && held.texture >= DisunityHost.FirstPlayerTextureIdentity && DisunityHost.PlayerTexture(held.texture) is null,
            "a 3D texture has no pixels a quad can sample, so its quads are left out");
    }

    private static void APlaceholderGlyphAtlasHasNoTexelsToDraw()
    {
        var renderer = NewRenderer();
        var atlas = new Texture2D(1, 1, TextureFormat.Alpha8, false);
        renderer.SetTexture(atlas);
        var undrawn = Read(renderer).Info.texture;
        Ensure(undrawn >= DisunityHost.FirstPlayerTextureIdentity && undrawn != atlas.RendererIdentity && DisunityHost.PlayerTexture(undrawn) is null,
            "a one-texel alpha texture holds no glyph, so its quads are left out");
        var filled = new Texture2D(2, 2, TextureFormat.Alpha8, false);
        renderer.SetTexture(filled);
        Ensure(Read(renderer).Info.texture == filled.RendererIdentity, "an alpha texture with more than one texel is drawn");
        var oneColour = new Texture2D(1, 1, TextureFormat.RGBA32, false);
        renderer.SetTexture(oneColour);
        Ensure(Read(renderer).Info.texture == oneColour.RendererIdentity, "a one-texel colour texture is drawn");
        renderer.SetTexture(Texture2D.whiteTexture);
        Ensure(Read(renderer).Info.texture == Texture2D.whiteTexture.RendererIdentity, "the white texture is drawn");
    }

    private static void AMaterialThatWritesNoColourHidesTheQuads()
    {
        var renderer = NewRenderer();
        var texture = new Texture2D(2, 2);
        var hidden = new Material(Canvas.GetDefaultCanvasMaterial());
        hidden.SetInt("_ColorMask", 0);
        renderer.materialCount = 1;
        renderer.SetMaterial(hidden, 0);
        renderer.SetTexture(texture);
        var undrawn = Read(renderer).Info.texture;
        Ensure(undrawn >= DisunityHost.FirstPlayerTextureIdentity && undrawn != texture.RendererIdentity && DisunityHost.PlayerTexture(undrawn) is null,
            "a texture drawn through a material with colour mask 0 has no texels");
        renderer.SetTexture(null);
        Ensure(Read(renderer).Info.texture == undrawn, "plain colour through a material with colour mask 0 is left out too");
        var shown = new Material(Canvas.GetDefaultCanvasMaterial());
        renderer.SetMaterial(shown, 0);
        Ensure(Read(renderer).Info.texture == 0, "a material that writes colour draws plain colour again");
        renderer.SetTexture(texture);
        Ensure(Read(renderer).Info.texture == texture.RendererIdentity, "a material that writes colour draws the texture");
        renderer.SetMaterial(hidden, 0);
        Ensure(Read(renderer).Info.texture == undrawn, "assigning the hiding material to a drawn renderer hides it");
        var partial = new Material(Canvas.GetDefaultCanvasMaterial());
        partial.SetInt("_ColorMask", 14);
        renderer.SetMaterial(partial, 0);
        Ensure(Read(renderer).Info.texture == texture.RendererIdentity, "a material that writes some colour channels still draws");
    }

    private static void AStencilWritingMaterialThatWritesNoColourKeepsItsTextureIdentity()
    {
        var renderer = NewRenderer();
        var texture = new Texture2D(2, 2);
        renderer.materialCount = 1;
        renderer.SetMaterial(StencilMask(GameMaskShader()), 0);
        renderer.SetTexture(texture);
        Ensure(Read(renderer).Info.texture == texture.RendererIdentity,
            "a colourless game-shader material that writes stencil keeps the real texture identity so its draw is submitted");
    }

    private static Shader GameMaskShader() =>
        DisunityHost.DeclareShader("Test/CanvasRendererGraphics/Mask", new ShaderDeclaration(3000, 1, 1, ["Pass"]), _ => { }, "shaders.bundle", 12);

    private static Material StencilMask(Shader shader)
    {
        var mask = new Material(shader);
        mask.SetInt("_ColorMask", 0);
        mask.SetInt("_StencilOp", 2);
        mask.SetInt("_StencilWriteMask", 1);
        return mask;
    }

    private static void AStencilMaskIsSubmittedWhenItsShaderReadsTheStencil()
    {
        var engine = Canvas.GetDefaultCanvasMaterial().shader;
        EnsureMaskSubmitted(engine, "a colourless UI/Default mask that writes stencil keeps the real texture identity");
        var sourceless = DisunityHost.DeclareShader("Test/CanvasRendererGraphics/Sourceless", new ShaderDeclaration(3000, 1, 1, ["Pass"]), _ => { });
        EnsureMaskLeftOut(sourceless, "a colourless stencil mask on a shader without a source is left out");
        // A player's UI/Default has a source. A second shader object of that name leaves the registered one without it.
        var sourced = new Shader("UI/Default");
        sourced.SetSource("shaders.bundle", 13);
        EnsureMaskSubmitted(sourced, "a colourless stencil mask on a UI/Default shader that has a source keeps the real texture identity");
    }

    private static void EnsureMaskLeftOut(Shader shader, string expectation)
    {
        var renderer = NewRenderer();
        var texture = new Texture2D(2, 2);
        renderer.materialCount = 1;
        renderer.SetMaterial(StencilMask(shader), 0);
        renderer.SetTexture(texture);
        var held = Read(renderer).Info.texture;
        Ensure(held >= DisunityHost.FirstPlayerTextureIdentity && held != texture.RendererIdentity && DisunityHost.PlayerTexture(held) is null,
            expectation);
    }

    private static void EnsureMaskSubmitted(Shader shader, string expectation)
    {
        var renderer = NewRenderer();
        var texture = new Texture2D(2, 2);
        renderer.materialCount = 1;
        renderer.SetMaterial(StencilMask(shader), 0);
        renderer.SetTexture(texture);
        Ensure(Read(renderer).Info.texture == texture.RendererIdentity, expectation);
    }

    private static unsafe uint StoredSpread(ulong identity)
    {
        var info = new DisunityTextureInfo();
        DisunityHost.ThrowIfError(NativeBindings.disunity_texture_read(DisunityHost.WorldHandle, identity, &info, null, 0));
        return info.distance_spread;
    }

    private static Material WithGradientScale(float scale)
    {
        var material = new Material(Canvas.GetDefaultCanvasMaterial());
        material.SetFloat("_GradientScale", scale);
        return material;
    }

    private static void ADistanceFieldMaterialMarksItsAtlas()
    {
        var renderer = NewRenderer();
        renderer.materialCount = 1;
        var atlas = new Texture2D(8, 8, TextureFormat.Alpha8, false);
        renderer.SetMaterial(WithGradientScale(6f), 0);
        renderer.SetTexture(atlas);
        Ensure(Read(renderer).Info.texture == atlas.RendererIdentity && StoredSpread(atlas.RendererIdentity) == 5,
            "an alpha atlas drawn with gradient scale 6 is stored as distance fields of spread 5");
        renderer.SetMaterial(WithGradientScale(10.4f), 0);
        Ensure(StoredSpread(atlas.RendererIdentity) == 9, "a new scale stores the atlas again with the rounded spread");
        var plain = new Texture2D(8, 8, TextureFormat.Alpha8, false);
        renderer.SetMaterial(WithGradientScale(1f), 0);
        renderer.SetTexture(plain);
        Ensure(StoredSpread(plain.RendererIdentity) == 0, "a scale of one marks nothing");
        renderer.SetMaterial(Canvas.GetDefaultCanvasMaterial(), 0);
        Ensure(StoredSpread(plain.RendererIdentity) == 0, "a material without a gradient scale marks nothing");
        var colour = new Texture2D(8, 8, TextureFormat.RGBA32, false);
        renderer.SetMaterial(WithGradientScale(6f), 0);
        renderer.SetTexture(colour);
        Ensure(StoredSpread(colour.RendererIdentity) == 0, "only alpha atlases hold distance fields");
    }
}
