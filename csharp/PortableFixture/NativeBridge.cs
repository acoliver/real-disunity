using System.Runtime.CompilerServices;
using System.Runtime.InteropServices;
using UnityEngine;
using UnityEngine.TextCore;
using UnityEngine.TextCore.LowLevel;
using Disunity.Hosting;

namespace PortableFixture;

/// <summary>Original integration fixture: one triangle of native objects with deterministic transforms.</summary>
public static class NativeBridge
{
    private static readonly HashSet<nint> Tokens = new();
    private static string LastError = "";
    private static int DestroyedBefore;
    private static int AssetsBefore;
    private static int AssetsCreatedBefore;
    private static bool CadenceFixtureActive;
    private static bool IdleFixtureActive;
    private static bool AuthoredResourcesLoaded;

    [UnmanagedCallersOnly]
    public static int ConfigureNativeLibrary(nint utf8Path)
    {
        try
        {
            DisunityHost.BeginBridgeSession(Marshal.PtrToStringUTF8(utf8Path)
                ?? throw new ArgumentException("native library path is required"));
            return 0;
        }
        catch { return -1; }
    }

    [MethodImpl(MethodImplOptions.NoInlining)]
    private static string? Missing() => null;

    /// <summary>
    /// Reads through a null reference, which .NET detects with a hardware fault and turns into a
    /// NullReferenceException inside the runtime's SIGSEGV handler, and catches it. A host whose
    /// thread keeps a signal stack too small for that handler crashes here instead.
    /// </summary>
    [MethodImpl(MethodImplOptions.NoInlining)]
    private static void CatchHardwareFault()
    {
        try
        {
            _ = Missing()!.Length;
            throw new InvalidOperationException("reading through a null reference did not fault");
        }
        catch (NullReferenceException)
        {
        }
    }

    [UnmanagedCallersOnly]
    public static int Run(nint utf8Fixture)
    {
        try
        {
            var path = Marshal.PtrToStringUTF8(utf8Fixture);
            var kind = path == null ? "" : File.ReadAllText(path).Trim();
            if (kind != "portable-terrain-fill-v1" && kind is not ("portable-lit-sprites-v1" or "portable-sprites-v1" or "portable-triangle-v1" or "portable-load-failure-v1" or "portable-callback-failure-v1" or "portable-long-failure-v1" or "portable-perspective-v1" or "portable-camera-rect-v1" or "portable-texture-v1" or "portable-atlas-v1" or "portable-mesh-v1" or "portable-compute-v1" or "portable-offscreen-v1" or "portable-retained-ui-v1" or "portable-legacy-text-v1" or "portable-ui-triangle-v1" or "portable-ui-target-v1" or "portable-ui-target-draw-v1" or "portable-ui-hidden-mask-v1" or "portable-pipeline-v1" or "portable-readback-v1" or "portable-screen-v1" or "portable-screen-mesh-v1" or "portable-screen-count-v1" or "portable-screen-refused-v1" or "portable-screen-ui-v1" or "portable-session-ui-v1" or "portable-resize-flush-v1" or "portable-authored-lighting-v1" or "portable-camera-canvas-v1" or "portable-camera-canvas-flush-v1" or "portable-camera-canvas-image-v1" or "portable-camera-canvas-conversion-v1" or "portable-camera-canvas-binding-v1" or "portable-camera-canvas-missing-v1" or "portable-camera-canvas-overlay-v1" or "portable-camera-canvas-mask-v1" or "portable-camera-canvas-queue-v1" or "portable-retained-camera-stack-v1" or "portable-retained-camera-stock-v1" or "portable-retained-terrain-mips-v1" or "portable-retained-terrain-mips-no-second-generation-v1" or "portable-retained-terrain-mips-base-only-v1" or "portable-world-canvas-v1" or "portable-world-sprite-v1" or "portable-authored-flush-v1" or "portable-authored-sky-v1" or "portable-authored-headless-v1" or "portable-authored-resize-v1" or "portable-authored-windowed-flush-v1" or "portable-authored-windowed-frame-v1" or "portable-authored-windowed-same-frame-v1" or "portable-pointer-v1" or "portable-world-pick-v1" or "portable-cadence-idle-v1" or "portable-cadence-move-v1" or "portable-idle-v1" or "portable-next-take-v1" or "portable-flush-recovery-v1" or "portable-retained-globals-v1" or "portable-setup-targets-v1"))
            {
                return -2;
            }
            CatchHardwareFault();
            TriangleBehaviour.FailUpdates = false;
            TriangleBehaviour.LongFailure = kind == "portable-long-failure-v1";
            var cadenceFixture = kind is "portable-cadence-idle-v1" or "portable-cadence-move-v1";
            var idleFixture = kind == "portable-idle-v1";
            CadenceFixtureActive = cadenceFixture;
            IdleFixtureActive = idleFixture;
            AssetsBefore = FixtureAsset.Destroyed;
            AssetsCreatedBefore = FixtureAsset.Created;
            DestroyedBefore = TriangleBehaviour.Destroyed;
            DisunityHost.LoadWorld();
            if (kind is "portable-authored-lighting-v1" or "portable-camera-canvas-v1" or "portable-camera-canvas-flush-v1" or "portable-camera-canvas-image-v1" or "portable-camera-canvas-conversion-v1" or "portable-camera-canvas-binding-v1" or "portable-camera-canvas-missing-v1" or "portable-camera-canvas-overlay-v1" or "portable-camera-canvas-mask-v1" or "portable-camera-canvas-queue-v1" or "portable-retained-camera-stack-v1" or "portable-retained-camera-stock-v1" or "portable-retained-terrain-mips-v1" or "portable-retained-terrain-mips-no-second-generation-v1" or "portable-retained-terrain-mips-base-only-v1" or "portable-world-canvas-v1" or "portable-world-sprite-v1" or "portable-authored-flush-v1" or "portable-authored-sky-v1" or "portable-authored-headless-v1" or "portable-authored-resize-v1" or "portable-authored-windowed-flush-v1" or "portable-authored-windowed-frame-v1" or "portable-authored-windowed-same-frame-v1")
            {
                var dataDirectory = Path.GetDirectoryName(Path.GetFullPath(path!))!;
                DisunityHost.LoadResources(Path.Combine(dataDirectory, "resources.json"), _ => typeof(NativeBridge).Assembly);
                AuthoredResourcesLoaded = true;
            }
            DisunityHost.SetRenderPipeline(null, null);
            var behaviours = cadenceFixture || idleFixture
                ? Array.Empty<TriangleBehaviour>()
                : Enumerable.Range(0, 3)
                    .Select(i => DisunityHost.AddComponent(new TriangleBehaviour(i))).ToArray();
            if (kind is "portable-sprites-v1" or "portable-lit-sprites-v1") AddSprites(behaviours, kind);
            if (kind == "portable-sprites-v1") AddCameraUi();
            if (kind == "portable-lit-sprites-v1") SpriteLightPulse.Create();
            if (kind is "portable-perspective-v1" or "portable-camera-rect-v1") AddPerspectiveCamera(kind == "portable-camera-rect-v1");
            if (kind == "portable-texture-v1") AddTexture();
            if (kind == "portable-atlas-v1") AddAtlas();
            if (kind == "portable-mesh-v1") AddMesh().sharedMaterial!.mainTexture = PixelTexture();
            if (kind == "portable-compute-v1")
            {
                AddMesh();
                AddTexture();
                AddCompute();
            }
            if (kind == "portable-offscreen-v1") OffscreenPass.Create();
            if (kind == "portable-setup-targets-v1") DisunityHost.CreateGameObject().AddComponent<SetupTargetsFixture>();
            if (kind == "portable-next-take-v1") NextTakeFixture.Create();
            if (kind == "portable-retained-globals-v1") RetainedGlobalsFixture.Create();
            if (kind == "portable-flush-recovery-v1") FlushRecoveryFixture.Run();
            if (kind == "portable-terrain-fill-v1") TerrainFillFixture.Create();
            if (kind == "portable-retained-ui-v1") RetainedUiFixture.Create();
            if (kind is "portable-pointer-v1" or "portable-world-pick-v1") DisunityHost.SetScreen(64, 64, 96f, 60f);
            if (kind == "portable-pointer-v1") DisunityHost.CreateGameObject().AddComponent<PointerFixture>();
            if (kind == "portable-world-pick-v1") DisunityHost.CreateGameObject().AddComponent<WorldPickFixture>();
            if (kind == "portable-legacy-text-v1") LegacyTextFixture.Create();
            if (kind == "portable-ui-triangle-v1") UiTriangleFixture.Create();
            if (kind == "portable-ui-target-v1") UiTargetFixture.Create();
            if (kind == "portable-ui-target-draw-v1") UiTargetDrawFixture.Create();
            if (kind == "portable-ui-hidden-mask-v1") UiHiddenMaskFixture.Create();
            if (kind == "portable-pipeline-v1") ProbePipeline.Install();
            if (kind == "portable-readback-v1") ReadbackFixture.Create();
            if (kind == "portable-screen-v1") ScreenFixture.Create();
            if (kind == "portable-screen-mesh-v1") ScreenMeshFixture.Create();
            if (kind == "portable-screen-refused-v1") ScreenRefusedFixture.Create();
            if (kind == "portable-screen-ui-v1") ScreenUiFixture.Create();
            if (kind == "portable-session-ui-v1") SessionUiFixture.Create();
            if (kind == "portable-screen-count-v1") ScreenCountFixture.Create();
            if (kind == "portable-resize-flush-v1") ResizeFlushFixture.Create();
            if (kind is "portable-cadence-idle-v1" or "portable-cadence-move-v1")
                CadenceFixture.Create(kind == "portable-cadence-move-v1");
            if (kind == "portable-authored-lighting-v1") AuthoredLightingFixture.Create();
            if (kind is "portable-camera-canvas-v1" or "portable-camera-canvas-flush-v1" or "portable-camera-canvas-image-v1" or "portable-camera-canvas-conversion-v1" or "portable-camera-canvas-binding-v1" or "portable-camera-canvas-missing-v1" or "portable-camera-canvas-overlay-v1" or "portable-camera-canvas-mask-v1" or "portable-camera-canvas-queue-v1")
                CameraCanvasFixture.Create(kind switch
                {
                    "portable-camera-canvas-flush-v1" => CameraCanvasFixture.Mode.Flush,
                    "portable-camera-canvas-image-v1" => CameraCanvasFixture.Mode.Image,
                    "portable-camera-canvas-conversion-v1" => CameraCanvasFixture.Mode.Conversion,
                    "portable-camera-canvas-binding-v1" => CameraCanvasFixture.Mode.Binding,
                    "portable-camera-canvas-missing-v1" => CameraCanvasFixture.Mode.Missing,
                    "portable-camera-canvas-overlay-v1" => CameraCanvasFixture.Mode.Overlay,
                    "portable-camera-canvas-mask-v1" => CameraCanvasFixture.Mode.Mask,
                    "portable-camera-canvas-queue-v1" => CameraCanvasFixture.Mode.Queue,
                    _ => CameraCanvasFixture.Mode.Whole,
                });
            if (kind == "portable-world-canvas-v1") WorldCanvasFixture.Create();
            if (kind == "portable-world-sprite-v1") WorldSpriteFixture.Create();
            AuthoredFlushFixture.Start(kind);
            AuthoredSkyFixture.Start(kind, path!);
            if (kind == "portable-authored-headless-v1") DisunityHost.CreateGameObject().AddComponent<AuthoredScreenFixture>().Headless = true;
            if (kind == "portable-authored-resize-v1") DisunityHost.CreateGameObject().AddComponent<AuthoredScreenFixture>();
            if (kind is "portable-retained-camera-stack-v1" or "portable-retained-camera-stock-v1")
            {
                bool stock = kind == "portable-retained-camera-stock-v1";
                RetainedCameraStackFixture.Create(stock);
                if (stock) AddMesh().sharedMaterial!.mainTexture = PixelTexture();
            }
            if (kind is "portable-retained-terrain-mips-v1" or "portable-retained-terrain-mips-no-second-generation-v1" or "portable-retained-terrain-mips-base-only-v1")
                RetainedTerrainMipFixture.Create(kind switch
                {
                    "portable-retained-terrain-mips-no-second-generation-v1" => "no-second-generation",
                    "portable-retained-terrain-mips-base-only-v1" => "base-only",
                    _ => "positive",
                });
            if (kind == "portable-load-failure-v1") throw new InvalidOperationException("fixture load failed after allocation");
            DisunityHost.Step(0.125f);
            if ((kind is "portable-pointer-v1" or "portable-world-pick-v1" or "portable-terrain-fill-v1" or "portable-setup-targets-v1") && DisunityHost.ScriptExceptionCount != 0)
                throw new InvalidOperationException(DisunityHost.FirstScriptException);
            if (cadenceFixture && (behaviours.Length != 0 || FixtureAsset.Created != AssetsCreatedBefore))
                throw new InvalidOperationException("cadence fixture created triangle callbacks or assets");
            if ((!cadenceFixture && behaviours.Any(b => b.Starts != 1 || b.Updates != 1 || b.LateUpdates != 1))
                || Time.Frame != 1 || Time.DeltaTime != 0.125f)
            {
                throw new InvalidOperationException("all lifecycle phases must run in the first step");
            }
            TriangleBehaviour.FailUpdates = kind is "portable-callback-failure-v1" or "portable-long-failure-v1";
            return 0;
        }
        catch (Exception error)
        {
            LastError = error.ToString();
            try { DisunityHost.UnloadWorld(); } catch (Exception cleanup) { LastError += cleanup.ToString(); }
            finally
            {
                try { UnloadAuthoredResources(); }
                catch (Exception cleanup) { LastError += cleanup.ToString(); }
            }
            return -3;
        }
    }

    private static void UnloadAuthoredResources()
    {
        if (!AuthoredResourcesLoaded) return;
        DisunityHost.UnloadResources();
        AuthoredResourcesLoaded = false;
    }

    private static void AddSprites(TriangleBehaviour[] behaviours, string kind)
    {
        foreach (var behaviour in behaviours)
        {
            var renderer = behaviour.gameObject.AddComponent<SpriteRenderer>();
            renderer.sprite = DisunityHost.CreateSprite(7, 8, 8, new Rect(0, 0, 2, 4), new Vector2(0.5f, 0.5f), 2);
            renderer.color = new Color(0.2f, 0.4f, 0.6f, 0.5f);
            renderer.flipX = true;
            renderer.sortingLayerID = 1;
            renderer.sortingOrder = 2;
            if (kind == "portable-lit-sprites-v1") renderer.sharedMaterial = Material.SpriteLit;
        }
    }
    /// <summary>A two pixel texture whose bytes the host can read once it has its renderer identity.</summary>
    private static Texture2D PixelTexture()
    {
        var texture = new Texture2D(2, 1, TextureFormat.RGBA32, false, true);
        texture.SetPixel(0, 0, new Color32(9, 8, 7, 6));
        texture.SetPixel(1, 0, new Color32(5, 4, 3, 2));
        return texture;
    }

    /// <summary>A two pixel texture that takes its renderer identity, (a sprite is made over it), so the host can read its bytes.</summary>
    private static void AddTexture()
    {
        var texture = PixelTexture();
        texture.wrapModeU = TextureWrapMode.Clamp;
        texture.filterMode = FilterMode.Trilinear;
        texture.anisoLevel = 4;
        Sprite.Create(texture, new Rect(0, 0, 2, 1), new Vector2(0.5f, 0.5f));
        AddLayeredTexture();
    }
    /// <summary>A three layer array of 2x1 texels that a material holds, so the host reads its layers, dimension and format: layer s
    /// has texels (10 s + 1, 2, 3, 255) and (10 s + 2, 2, 3, 255).</summary>
    private static void AddLayeredTexture()
    {
        var layers = new Texture2DArray(2, 1, 3, TextureFormat.RGBA32, false, true);
        for (var layer = 0; layer < 3; layer++)
            layers.SetPixels32([new Color32((byte)(10 * layer + 1), 2, 3, 255), new Color32((byte)(10 * layer + 2), 2, 3, 255)], layer);
        var material = new Material(DisunityHost.RegisterShader("Fixture/Layers"));
        material.SetTexture("_Layers", layers);
        DisunityHost.CreateGameObject().AddComponent<MeshRenderer>().sharedMaterial = material;
    }
    /// <summary>An Alpha8 atlas that takes its renderer identity and then has a distance field glyph drawn into it, as TextMesh Pro does.</summary>
    private static void AddAtlas()
    {
        var atlas = new Texture2D(64, 64, TextureFormat.Alpha8, false, true);
        Sprite.Create(atlas, new Rect(0, 0, 64, 64), new Vector2(0.5f, 0.5f));
        FontEngine.LoadFontFace(SyntheticFont.Bytes(), 40);
        var free = new List<GlyphRect> { new(0, 0, 64, 64) };
        FontEngine.TryAddGlyphToTexture(1, 4, GlyphPackingMode.BestShortSideFit, free,
            new List<GlyphRect>(), GlyphRenderMode.SDFAA, atlas, out _);
    }
    /// <summary>A scripted quad of two triangle sub-meshes and a line sub-mesh, with tangents and second texture coordinates, one
    /// material and a position, so the host can read the mesh, its channels and where it is drawn. Returns its renderer.</summary>
    private static MeshRenderer AddMesh()
    {
        var shown = DisunityHost.CreateGameObject();
        shown.transform.position = new Vector3(3, 0, 2);
        var mesh = new Mesh
        {
            vertices = [new Vector3(0, 0, 0), new Vector3(1, 0, 0), new Vector3(1, 1, 0), new Vector3(0, 1, 0)],
            uv = [new Vector2(0, 0), new Vector2(1, 0), new Vector2(1, 1), new Vector2(0, 1)],
            tangents = [new Vector4(1, 0, 0, 1), new Vector4(1, 0, 0, 1), new Vector4(1, 0, 0, 1), new Vector4(1, 0, 0, 1)],
            uv2 = [new Vector2(0, 0), new Vector2(0.5f, 0), new Vector2(0.5f, 0.5f), new Vector2(0, 0.5f)],
            subMeshCount = 3,
        };
        mesh.SetTriangles(new[] { 0, 2, 1 }, 0);
        mesh.SetTriangles(new[] { 0, 3, 2 }, 1);
        mesh.SetIndices(new[] { 0, 1, 1, 2 }, MeshTopology.Lines, 2);
        shown.AddComponent<MeshFilter>().sharedMesh = mesh;
        var material = new Material(DisunityHost.RegisterShader("Fixture/Plain"));
        material.SetColor("_Color", new Color(0.25f, 0.5f, 0.75f, 1f));
        var renderer = shown.AddComponent<MeshRenderer>();
        renderer.sharedMaterials = [material, null];
        return renderer;
    }
    /// <summary>Two dispatches of a compute shader into one buffer, a kernel size the plan does not state, and a read-back of the buffer:
    /// the reads flush, so a host that executes the work shows in the position of an object, where (x, y) are what the host wrote for
    /// the two dispatches and z is the size it stated for the second kernel (100 x + 10 y + z).</summary>
    private static void AddCompute()
    {
        var shader = DisunityHost.RegisterComputeShader("Fixture/Fill", "fixture.assets", 7, [("Fill", [8u, 8u, 1u]), ("Late", null)]);
        var buffer = new ComputeBuffer(2, 4);
        shader.SetBuffer(0, "_Output", buffer);
        shader.SetBuffer(1, "_Output", buffer);
        shader.SetInt("_Width", 64);
        shader.Dispatch(0, 3, 2, 1);
        shader.Dispatch(1, 5, 1, 1);
        shader.GetKernelThreadGroupSizes(1, out var x, out var y, out var z);
        // The size query drained both dispatches. Give GetData distinct work to flush.
        var source = new RenderTexture(1, 1, 0);
        var target = new RenderTexture(1, 1, 0);
        Graphics.Blit(source, target);
        var result = new int[2];
        buffer.GetData(result);
        DisunityHost.CreateGameObject().transform.position = new Vector3(result[0], result[1], x * 100 + y * 10 + z);
        AddReadPixels();
    }
    /// <summary>A read of a render texture rectangle, which flushes: the host answers each texel with its column, its row and 0.5, so the
    /// position of an object shows where the rectangle started and that the rows came back in order (the texel at column 1, row 0 of
    /// the rectangle at (1, 1) is (2, 1, 0.5)).</summary>
    private static void AddReadPixels()
    {
        var source = new RenderTexture(4, 2, 0);
        RenderTexture.active = source;
        var target = new Texture2D(2, 1, TextureFormat.RGBAFloat, false);
        target.ReadPixels(new Rect(1, 1, 2, 1), 0, 0);
        RenderTexture.active = null;
        var texel = target.GetPixel(1, 0);
        DisunityHost.CreateGameObject().transform.position = new Vector3(texel.r, texel.g, texel.b);
    }
    private static void AddPerspectiveCamera(bool partialRect)
    {
        var camera = DisunityHost.CreateGameObject().AddComponent<Camera>();
        camera.orthographic = false;
        camera.fieldOfView = 90;
        camera.nearClipPlane = 0.5f;
        camera.farClipPlane = 200;
        if (partialRect) camera.rect = new Rect(0, 0, 0.5f, 1);
    }
    private static void AddCameraUi()
    {
        var camera = DisunityHost.CreateGameObject();
        camera.transform.position = new Vector3(0, 0, -10);
        camera.AddComponent<Camera>();
        var canvas = DisunityHost.CreateGameObject();
        var rect = canvas.AddComponent<RectTransform>();
        canvas.AddComponent<Canvas>().renderMode = RenderMode.ScreenSpaceOverlay;
        var label = DisunityHost.CreateGameObject();
        var child = label.AddComponent<RectTransform>();
        child.SetParent(rect, false);
        child.sizeDelta = new Vector2(30, 20);
        child.anchoredPosition = new Vector2(11, -3);
        var text = DisunityHost.CreateText(label, DisunityHost.RegisterFont(SyntheticFont.Bytes()));
        text.text = "AB";
        text.fontSize = 12;
    }

    /// <summary>
    /// Whether the main program, which is the engine image when the host is an executable that links
    /// the engine, exports <paramref name="utf8Name"/>: the lookup the engine's imports bind through.
    /// Returns 1 if it does, 0 if it does not and -1 on a failure.
    /// </summary>
    [UnmanagedCallersOnly]
    public static int MainProgramExport(nint utf8Name)
    {
        try
        {
            var name = Marshal.PtrToStringUTF8(utf8Name) ?? throw new ArgumentException("an export name is required");
            return System.Runtime.InteropServices.NativeLibrary.TryGetExport(
                System.Runtime.InteropServices.NativeLibrary.GetMainProgramHandle(), name, out _) ? 1 : 0;
        }
        catch (Exception error) { LastError = error.ToString(); return -1; }
    }

    [UnmanagedCallersOnly]
    public static ulong WorldHandle() => DisunityHost.WorldHandle;

    [UnmanagedCallersOnly]
    public static int SetScreen(uint width, uint height)
    {
        try { DisunityHost.SetViewport(width, height); return 0; }
        catch (Exception error) { LastError = error.ToString(); return -1; }
    }

    [UnmanagedCallersOnly]
    public static int Unload()
    {
        try
        {
            var loaded = DisunityHost.IsLoaded;
            if (loaded && !CadenceFixtureActive && !IdleFixtureActive && FixtureAsset.Destroyed != AssetsBefore + 3 && Time.Frame > 1) throw new InvalidOperationException("Rust-driven frame omitted asset teardown");
            try { DisunityHost.UnloadWorld(); }
            finally { UnloadAuthoredResources(); }
            if (loaded && CadenceFixtureActive && (FixtureAsset.Created != AssetsCreatedBefore || FixtureAsset.Destroyed != AssetsBefore || TriangleBehaviour.Destroyed != DestroyedBefore))
                throw new InvalidOperationException("cadence fixture invoked triangle callbacks or created assets");
            if (loaded && !CadenceFixtureActive && !IdleFixtureActive && FixtureAsset.Destroyed != AssetsBefore + 3) throw new InvalidOperationException("live asset teardown omitted");
            if (loaded && !CadenceFixtureActive && !IdleFixtureActive && !TriangleBehaviour.FailUpdates && TriangleBehaviour.Destroyed != DestroyedBefore + 3)
                throw new InvalidOperationException("native image did not remain available through final callbacks");
            return 0;
        }
        catch (Exception error) { LastError = error.ToString(); return -1; }
    }

    [UnmanagedCallersOnly]
    public static int RenderFrame()
    {
        try { DisunityHost.RenderFrame(); return 0; }
        catch (Exception error) { LastError = error.ToString(); return -1; }
    }

    [UnmanagedCallersOnly]
    public static int Dispatch(ulong identity, uint message)
    {
        try { DisunityHost.Dispatch(identity, message); return 0; }
        catch (Exception error) { DisunityHost.ReportFault(); LastError = error.ToString(); return -1; }
    }

    [UnmanagedCallersOnly]
    public static unsafe int Error(byte* output, uint capacity, uint* written)
    {
        var bytes = System.Text.Encoding.UTF8.GetBytes(LastError);
        *written = checked((uint)bytes.Length);
        if (capacity < bytes.Length) return 2;
        bytes.CopyTo(new Span<byte>(output, (int)capacity));
        return 0;
    }

    [UnmanagedCallersOnly]
    public static unsafe int ReadPosition(ulong handle, float* xyz)
    {
        try
        {
            var value = DisunityHost.ObjectPosition(handle);
            xyz[0] = value.x; xyz[1] = value.y; xyz[2] = value.z;
            return 0;
        }
        catch (Exception error) { LastError = error.ToString(); return -1; }
    }

    [UnmanagedCallersOnly]
    public static nint TokenAlloc()
    {
        var token = GCHandle.ToIntPtr(GCHandle.Alloc(new object()));
        Tokens.Add(token);
        return token;
    }

    [UnmanagedCallersOnly]
    public static void TokenFree(nint token)
    {
        if (Tokens.Remove(token)) { GCHandle.FromIntPtr(token).Free(); }
    }

    [UnmanagedCallersOnly]
    public static int TokenLive() => Tokens.Count;
}
