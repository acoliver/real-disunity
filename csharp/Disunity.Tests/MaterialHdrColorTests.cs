using System.Text.Json;
using Disunity.Hosting;
using UnityEngine;
using static GraphicsTestSupport;

internal static class MaterialHdrColorTests
{
    private static readonly Color Hdr = new(0.1703f, 0.2712f, 0.4057f, 1f);
    private static readonly Color Plain = new(1f, 0.9256f, 0.8512f, 1f);

    [ManagedTest("MaterialHdrColorTests.Run", Library = LibraryUse.Before, TypedGraphics = true, InFullRun = true, Order = 161)]
    public static void Run()
    {
        DisunityHost.LoadWorld();
        try
        {
            foreach (var space in new[] { ColorSpace.Linear, ColorSpace.Gamma })
            {
                DisunityHost.SetColorSpace(space);
                var flagged = ShaderFor("Flagged", ["_FogColor2"]);
                var plain = ShaderFor("Plain", []);
                var material = new Material(flagged);
                material.SetColor("_FogColor2", Hdr);
                material.SetColor(Shader.PropertyToID("_FogColor2"), Hdr);
                Same(Hdr, material.GetColor("_FogColor2"), "flagged set/get name");
                Same(Hdr, material.GetColor(Shader.PropertyToID("_FogColor2")), "flagged set/get ID");
                material.SetColor("_UnselectedColor", Plain);
                Same(space == ColorSpace.Linear ? new Color(1f, .8391f, .6943f, 1f) : Plain,
                    (Color)material.GetVector("_UnselectedColor"), "unflagged colour conversion");
                Same(Hdr, WorldColor(material, "_FogColor2"), "planned flagged colour reaches world unchanged");
                var copy = new Material(material);
                Same(Hdr, copy.GetColor("_FogColor2"), "copy preserves flagged rule");
                material.shader = plain;
                Same(Hdr, material.GetColor("_FogColor2"), "shader change retains game value");
                material.shader = flagged;
                Same(Hdr, material.GetColor("_FogColor2"), "shader change back retains game value");
                var vector = new Material(flagged);
                vector.SetVector("_FogColor2", (Vector4)Hdr);
                vector.shader = plain;
                vector.shader = flagged;
                Same(Hdr, vector.GetVector("_FogColor2"), "SetVector survives shader changes");
                var block = new MaterialPropertyBlock();
                block.SetColor("_FogColor2", Hdr);
                Same(space == ColorSpace.Linear ? Hdr.linear : Hdr, block.GetVector("_FogColor2"), "property block retains conversion");
            }
        }
        finally { QualitySettings.Reset(); DisunityHost.UnloadWorld(); }
    }

    private static Shader ShaderFor(string suffix, string[] hdr) => DisunityHost.DeclareShader(
        $"Test/MaterialHDR/{suffix}", new ShaderDeclaration(2000, 1, 1, ["Pass"], HdrColors: hdr), _ => { });

    private static Color WorldColor(Material material, string name)
    {
        var read = WorldGraphicsTests.Read(0, material.WorldLink.Id, name);
        return new Color(read.vector_x, read.vector_y, read.vector_z, read.vector_w);
    }

    private static void Same(Color expected, Color actual, string message) => Near(expected, actual, 1e-5f, message);
}
