using Disunity.Hosting;
using UnityEngine;
using UnityEngine.Rendering;

namespace PortableFixture;

internal sealed class RetainedTerrainMipFixture : MonoBehaviour
{
    private static readonly Color Sentinel = new(1f, 0f, 1f, 1f);
    private readonly RenderTexture _source = new(8, 8, 0, RenderTextureFormat.ARGB32, RenderTextureReadWrite.Linear)
    {
        useMipMap = true,
        autoGenerateMips = false,
    };
    private readonly RenderTexture _first = new(4, 4, 0, RenderTextureFormat.ARGB32, RenderTextureReadWrite.Linear);
    private readonly RenderTexture _grab = new(4, 4, 0, RenderTextureFormat.ARGB32, RenderTextureReadWrite.Linear);
    private readonly RenderTexture _second = new(4, 4, 0, RenderTextureFormat.ARGB32, RenderTextureReadWrite.Linear);
    private Material _material = null!;
    private Mesh _mesh = null!;
    private bool _submitted;
    private bool _omitSecondGeneration;
    private bool _readBaseOnly;
    private int _updates;

    internal static void Create(string mode)
    {
        var fixture = DisunityHost.CreateGameObject().AddComponent<RetainedTerrainMipFixture>();
        fixture._omitSecondGeneration = mode == "no-second-generation";
        fixture._readBaseOnly = mode == "base-only";
        fixture._material = Resources.Load<Material>("fixture/terrain-mip")
            ?? throw new InvalidOperationException("terrain mip material was not loaded");
        fixture._mesh = new Mesh
        {
            vertices = [new(-1f, -1f, 0.5f), new(1f, -1f, 0.5f), new(1f, 1f, 0.5f), new(-1f, 1f, 0.5f)],
            uv = [new(0f, 0f), new(1f, 0f), new(1f, 1f), new(0f, 1f)],
            triangles = [0, 1, 2, 0, 2, 3],
        };
    }

    private void Update()
    {
        // The load step advances scripts once before the viewer owns an encoder. The witnesses are
        // drawn on the first retained frame; the next frame only clears the screen, because the
        // terminal path verifies clear/copy ancestry and the composed capture is taken before it.
        ++_updates;
        if (_updates == 3)
        {
            using var terminal = new CommandBuffer { name = "Retained terrain mip terminal clear" };
            terminal.SetRenderTarget(new RenderTargetIdentifier(BuiltinRenderTextureType.CameraTarget));
            terminal.ClearRenderTarget(false, true, new Color(1f, 1f, 0f, 1f));
            var terminalContext = new ScriptableRenderContext();
            terminalContext.ExecuteCommandBuffer(terminal);
            terminalContext.Submit();
            return;
        }
        if (_updates == 1 || _submitted) return;
        _submitted = true;
        using var commands = new CommandBuffer { name = "Retained terrain mip continuity" };
        WriteSource(commands, new Color(252f / 255f, 0f, 0f, 1f));
        commands.GenerateMips(_source);
        DrawWitness(commands, _first, _source, 1);
        commands.CopyTexture(_first, 0, 0, _grab, 0, 0);
        WriteSource(commands, new Color(0f, 0f, 252f / 255f, 1f));
        if (!_omitSecondGeneration) commands.GenerateMips(_source);
        DrawWitness(commands, _second, _source, _readBaseOnly ? 3 : 4);

        var screen = new RenderTargetIdentifier(BuiltinRenderTextureType.CameraTarget);
        commands.SetRenderTarget(screen);
        commands.ClearRenderTarget(false, true, Sentinel);
        DrawSample(commands, _grab, 2, new Vector4(0.25f, 0.25f, -0.5f, 0f));
        DrawSample(commands, _second, 2, new Vector4(0.25f, 0.25f, 0.5f, 0f));
        var context = new ScriptableRenderContext();
        context.ExecuteCommandBuffer(commands);
        context.Submit();
    }

    private void WriteSource(CommandBuffer commands, Color tint)
    {
        commands.SetRenderTarget(_source);
        commands.ClearRenderTarget(false, true, Color.clear);
        Draw(commands, 0, tint, null, new Vector4(1f, 1f, 0f, 0f));
    }

    private void DrawWitness(CommandBuffer commands, RenderTexture target, RenderTexture source, int pass)
    {
        commands.SetRenderTarget(target);
        commands.ClearRenderTarget(false, true, Color.clear);
        Draw(commands, pass, Color.white, source, new Vector4(1f, 1f, 0f, 0f));
    }

    private void DrawSample(CommandBuffer commands, RenderTexture source, int pass, Vector4 place) =>
        Draw(commands, pass, Color.white, source, place);

    private void Draw(CommandBuffer commands, int pass, Color tint, Texture? source, Vector4 place)
    {
        var properties = new MaterialPropertyBlock();
        properties.SetVector("_Place", place);
        properties.SetColor("_Tint", tint);
        if (source != null) properties.SetTexture("_Albedo", source);
        commands.DrawMesh(_mesh, Matrix4x4.identity, _material, 0, pass, properties);
    }
}
