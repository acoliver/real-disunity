using Disunity.Hosting;
using UnityEngine;
using UnityEngine.Experimental.Rendering;
using UnityEngine.Rendering;

namespace PortableFixture;

internal sealed class TerrainFillFixture : MonoBehaviour
{
    private const int Slices = 32;
    private const int Side = 8;
    private Camera _camera = null!;
    private RenderTexture _array = null!;
    private RenderTexture _packed = null!;
    private ComputeShader _pack = null!;
    private Pipeline _pipeline = null!;
    private bool _ran;

    internal static void Create()
    {
        var fixture = DisunityHost.CreateGameObject().AddComponent<TerrainFillFixture>();
        fixture._array = new RenderTexture(new RenderTextureDescriptor(Side, Side, GraphicsFormat.R8G8B8A8_UNorm, 0)
        {
            dimension = TextureDimension.Tex2DArray,
            volumeDepth = Slices,
        });
        fixture._packed = new RenderTexture(Slices * Side, Side, 0, GraphicsFormat.R8G8B8A8_UNorm) { enableRandomWrite = true };
        fixture._camera = DisunityHost.CreateGameObject().AddComponent<Camera>();
        fixture._camera.enabled = false;
        fixture._camera.targetTexture = new RenderTexture(Side, Side, 0, GraphicsFormat.R8G8B8A8_UNorm);
        // Live textures omitted by this update must not multiply record inspections.
        for (var i = 0; i < Slices; i++)
            new RenderTexture(Side, Side, 0, GraphicsFormat.R8G8B8A8_UNorm).Create();
        fixture._pack = DisunityHost.RegisterComputeShader("Fixture/PackSlices", "terrain-fill.assets", 1, [("Pack", [8u, 8u, 1u])]);
        DisunityHost.SetRenderPipeline(ScriptableObject.CreateInstance<PipelineAsset>(), null);
        DisunityHost.ApplyRenderPipelines(_ => { });
        fixture._pipeline = (Pipeline)RenderPipelineManager.currentPipeline!;
    }

    private void Update()
    {
        if (_ran) return;
        _ran = true;
        _array.Create();
        for (var slice = 0; slice < Slices; slice++)
        {
            _pipeline.Slice = slice;
            _camera.transform.position = new Vector3(slice, 0, -10);
            _camera.Render();
            Graphics.CopyTexture(_camera.targetTexture!, 0, 0, _array, slice, 0);
        }
        _pack.SetTexture(0, "_Source", _array);
        _pack.SetTexture(0, "_Out", _packed);
        _pack.Dispatch(0, Slices, 1, 1);
        CheckPixels();
        CheckReadBurst();
    }

    private void CheckReadBurst()
    {
        var target = _camera.targetTexture!;
        var read = new Texture2D(2, 2, TextureFormat.RGBA32, false, true);
        var previous = RenderTexture.active;
        RenderTexture.active = target;
        var rect = new Rect(1, 5, 2, 2);
        for (var slice = 0; slice < 4; slice++)
        {
            Graphics.CopyTexture(_array, slice, 0, target, 0, 0);
            read.ReadPixels(rect, 0, 0);
            var pixels = read.GetPixels32();
            RequireColor(pixels, SliceColor(slice));
            var changed = pixels[0];
            changed.b = (byte)(255 - changed.b);
            Array.Fill(pixels, changed);
            read.SetPixels32(pixels);
            read.Apply();
            Graphics.Blit(read, target);
            read.ReadPixels(rect, 0, 0);
            RequireColor(read.GetPixels32(), changed);
        }
        RenderTexture.active = previous;
    }

    private static void RequireColor(Color32[] pixels, Color32 expected)
    {
        if (pixels.Length != 4 || pixels.Any(pixel => !pixel.Equals(expected)))
            throw new InvalidOperationException($"Expected four pixels of {expected}, got {string.Join(", ", pixels)}");
    }

    private void CheckPixels()
    {
        var read = new Texture2D(Slices * Side, Side, TextureFormat.RGBA32, false, true);
        var previous = RenderTexture.active;
        RenderTexture.active = _packed;
        read.ReadPixels(new Rect(0, 0, Slices * Side, Side), 0, 0);
        RenderTexture.active = previous;
        var pixels = read.GetPixels32();
        for (var i = 0; i < pixels.Length; i++)
        {
            var slice = i % (Slices * Side) / Side;
            if (!pixels[i].Equals((Color32)SliceColor(slice)))
                throw new InvalidOperationException($"Slice {slice} pixel {i}: got {pixels[i]}, expected {SliceColor(slice)}");
        }
    }

    private static Color SliceColor(int slice) => new(slice % 2, slice / 2 % 2, slice / 4 % 2, 1);

    private sealed class PipelineAsset : RenderPipelineAsset
    {
        protected override RenderPipeline CreatePipeline() => new Pipeline();
    }

    private sealed class Pipeline : RenderPipeline
    {
        internal int Slice;

        protected override void Render(ScriptableRenderContext context, List<Camera> cameras)
        {
            if (cameras.Count == 0) return;
            var camera = cameras.Single();
            if (!camera.TryGetCullingParameters(out var parameters))
                throw new InvalidOperationException("Burst camera has no cull parameters");
            var culled = context.Cull(ref parameters);
            var drawing = new DrawingSettings(new ShaderTagId("Alpha"), new SortingSettings(camera));
            var list = new RendererListParams(culled, drawing, new FilteringSettings(RenderQueueRange.all));
            var renderers = context.CreateRendererList(ref list);
            context.SetupCameraProperties(camera);
            using var commands = new CommandBuffer();
            commands.SetRenderTarget(camera.targetTexture!);
            commands.ClearRenderTarget(false, true, SliceColor(Slice));
            commands.DrawRendererList(renderers);
            context.ExecuteCommandBuffer(commands);
            context.Submit();
        }
    }
}
