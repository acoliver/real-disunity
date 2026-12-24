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
                Same(space == ColorSpace.Linear ? Plain.linear : Plain,
                    (Color)material.GetVector("_UnselectedColor"), "unflagged colour conversion");
                Same(Hdr, WorldColor(material, "_FogColor2"), "planned flagged colour reaches world unchanged");
                var copy = new Material(material);
                Same(Hdr, copy.GetColor("_FogColor2"), "copy preserves flagged rule");
                var plainExpected = space == ColorSpace.Linear ? Hdr.linear : Hdr;
                material.shader = plain;
                Same(Hdr, material.GetColor("_FogColor2"), "shader change retains game value");
                Same(plainExpected, WorldColor(material, "_FogColor2"), "plain shader receives converted saved colour");
                material.shader = flagged;
                Same(Hdr, material.GetColor("_FogColor2"), "shader change back retains game value");
                Same(Hdr, WorldColor(material, "_FogColor2"), "flagged shader receives saved colour");
                var exact = new Color(.1703f, .2712f, .4057f, .73f);
                material.SetColor("_FogColor2", exact);
                material.shader = plain;
                material.shader = flagged;
                Same(exact, material.GetColor("_FogColor2"), "shader changes preserve exact game color");
                material.shader = null!;
                Same(exact, material.GetColor("_FogColor2"), "null shader retains game value");
                material.SetColor("_NoShader", Plain);
                Same(Plain, material.GetColor("_NoShader"), "SetColor/GetColor without shader");
                material.shader = flagged;
                Same(exact, material.GetColor("_FogColor2"), "shader restored after null");
                var vector = new Material(flagged);
                vector.SetVector("_FogColor2", (Vector4)Hdr);
                vector.shader = plain;
                vector.shader = flagged;
                Same(Hdr, vector.GetVector("_FogColor2"), "SetVector survives shader changes");
                var lerpStart = new Material(flagged);
                var lerpEnd = new Material(flagged);
                var lerped = new Material(flagged);
                lerpStart.SetColor("_FogColor2", Hdr);
                lerpEnd.SetVector("_FogColor2", (Vector4)Plain);
                lerped.Lerp(lerpStart, lerpEnd, .5f);
                var expectedLerp = Vector4.Lerp((Vector4)(space == ColorSpace.Linear ? Hdr : Hdr), (Vector4)Plain, .5f);
                Same((Color)expectedLerp, (Color)lerped.GetVector("_FogColor2"), "Lerp keeps vector interpolation");
                Same((Color)expectedLerp, lerped.GetColor("_FogColor2"), "Lerp color matches shader rule");
                lerped.shader = plain;
                Same((Color)expectedLerp, lerped.GetColor("_FogColor2"), "Lerp result follows shader change");
                var copied = new Material(plain);
                copied.CopyPropertiesFromMaterial(material);
                Same(material.GetColor("_FogColor2"), copied.GetColor("_FogColor2"), "copy between shader rules preserves color");
                using var shaderPlan = JsonDocument.Parse("""{"name":"Test/MaterialHDR/Planned","render_queue":2000,"pass_count":1,"subshader_count":1,"pass_names":["Pass"],"tags":[],"fallback":"","hdr_colors":["_FogColor2"]}""");
                var plannedShader = PlayerShaders.Build(shaderPlan.RootElement, _ => { });
                using var materialPlan = JsonDocument.Parse("""{"name":"Planned","shader":0,"render_queue":-1,"keywords":[],"tags":[],"disabled_passes":[],"floats":[],"ints":[],"colors":[["_FogColor2",[0.1703,0.2712,0.4057,1]]],"textures":[]}""");
                var planned = PlayerMaterials.Build(materialPlan.RootElement, _ => plannedShader);
                Same(Hdr, WorldColor(planned, "_FogColor2"), "planned flagged saved color reaches world");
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
