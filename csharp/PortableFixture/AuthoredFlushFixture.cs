using System.Runtime.CompilerServices;
using System.Runtime.InteropServices;
using Disunity.Hosting;
using UnityEngine;
using UnityEngine.Experimental.Rendering;
using UnityEngine.Rendering;

namespace PortableFixture;

internal static unsafe class AuthoredFlushFixture
{
    internal static void Run()
    {
        using var commands = new CommandBuffer();
        var input = new RenderTexture(4, 4, 0, GraphicsFormat.R8G8B8A8_UNorm);
        var output = new RenderTexture(4, 4, 0, GraphicsFormat.R8G8B8A8_UNorm) { enableRandomWrite = true };
        var integer = new RenderTexture(4, 4, 0, GraphicsFormat.R8_UInt);
        var material = Resources.Load<Material>("fixture/camera-marker")!;
        var mesh = Quad();
        commands.SetRenderTarget(input);
        commands.ClearRenderTarget(false, true, new Color(1, 0, 1, 1));
        commands.SetGlobalVector("_Tint", new Vector4(1, 0, 0, 1));
        Draw(commands, mesh, material, 0.5f, -0.5f);
        commands.SetGlobalVector("_Tint", new Vector4(0, 1, 0, 1));
        Draw(commands, mesh, material, 0.5f, 0);
        Execute(commands);

        using var buffer = new ComputeBuffer(16, 4);
        var compute = DisunityHost.RegisterComputeShader("Fixture/Transform", "flush.assets", 1, [("Copy", [2u, 2u, 1u])]);
        compute.SetTexture(0, "_Heights", input);
        compute.SetTexture(0, "_Image", output);
        compute.SetBuffer(0, "_Output", buffer);
        compute.Dispatch(0, 2, 2, 1);
        var first = WorldGraphics.RecordReadPixels(output.WorldId, 0, 0, 4, 4);
        var invalid = WorldGraphics.RecordReadPixels(integer.WorldId, 0, 0, 4, 4);
        var missing = DisunityHost.RegisterComputeShader("Fixture/Missing", "missing.assets", 1, [("Copy", [2u, 2u, 1u])]);
        missing.Dispatch(0, 1, 1, 1);

        commands.Clear();
        commands.SetGlobalVector("_Tint", new Vector4(0, 0, 1, 1));
        commands.SetRenderTarget(input);
        Draw(commands, mesh, material, 1, 0);
        Execute(commands);
        var last = WorldGraphics.RecordReadPixels(input.WorldId, 0, 0, 4, 4);
        WorldCompute.Flush();

        if (!(first < invalid && invalid < last))
            throw new InvalidOperationException("ReadPixels request identity order was lost");
        if (TakePixels(invalid).Length != 0)
            throw new InvalidOperationException("ReadPixels refusal was lost");
        CheckPixels(first, [0, 1, 0, 1]);
        CheckPixels(last, [0, 0, 1, 1]);
        var words = new uint[16];
        buffer.ReadWritten(0, MemoryMarshal.AsBytes(words.AsSpan()));
        if (words.Any(word => word != 37u))
            throw new InvalidOperationException($"Unexpected compute words: {string.Join(", ", words)}");
    }

    internal static Mesh Quad() => new()
        {
        vertices = [new(-1, -1, 0.5f), new(1, -1, 0.5f), new(1, 1, 0.5f), new(-1, 1, 0.5f)],
        uv = [new(0, 0), new(1, 0), new(1, 1), new(0, 1)],
        triangles = [0, 1, 2, 0, 2, 3],
    };

    internal static void Draw(CommandBuffer commands, Mesh mesh, Material material, float scale, float offset)
    {
        var block = new MaterialPropertyBlock();
        block.SetVector("_Place", new Vector4(scale, 1, offset, 0));
        commands.DrawMesh(mesh, Matrix4x4.identity, material, 0, 0, block);
    }

    internal static void Execute(CommandBuffer commands)
    {
        var context = new ScriptableRenderContext();
        context.ExecuteCommandBuffer(commands);
        context.Submit();
    }

    private static void CheckPixels(ulong request, float[] expected)
    {
        var pixels = TakePixels(request);
        if (pixels.Length != 64 || pixels.Where((value, at) => value != expected[at % 4]).Any())
            throw new InvalidOperationException($"Unexpected pixels for {request}: {string.Join(", ", pixels)}");
    }

    private static float[] TakePixels(ulong request)
    {
        var result = new Visit();
        WorldGraphics.TakePixels(request, &CopyPixels, &result);
        if (result.Count > 64) throw new InvalidOperationException("ReadPixels answered with too many floats");
        return new ReadOnlySpan<float>(result.Pixels, result.Count).ToArray();
    }

    private struct Visit
    {
        internal fixed float Pixels[64];
        internal int Count;
    }

    [UnmanagedCallersOnly(CallConvs = [typeof(CallConvCdecl)])]
    private static void CopyPixels(void* context, float* rgba, uint count)
    {
        var result = (Visit*)context;
        result->Count = (int)count;
        if (count <= 64)
            new ReadOnlySpan<float>(rgba, (int)count).CopyTo(new Span<float>(result->Pixels, 64));
    }
}
