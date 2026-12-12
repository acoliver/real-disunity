using System.Runtime.InteropServices;
using System.Text;
using System.Text.Json;
using System.Text.Json.Nodes;
using Disunity.Hosting;
using Disunity.Play;
using UnityEngine;
using UnityEngine.SceneManagement;

/// <summary>A built player's zero-length legacy font name draws with the Liberation Sans Regular face
/// the bridge distributes: the boot scene, a later scene, a resource font and a resource prefab each
/// resolve the name through the one shared resolver in <see cref="PlayerRun"/>, an exact-name
/// <c>fonts</c> map still overrides the bundled default with glyph-distinct bytes, and an embedded
/// nonempty range still wins even when its name is mapped. Any zero-length player font uses the
/// bundled default; project font handling stays unchanged. Every check runs through the maintained
/// <see cref="PlayBridge"/> entry points against the native library the runner was given.</summary>
internal static class PlayerDefaultFontTests
{
    private const string Legacy = "LegacyRuntime";
    private const string Mapped = "Mapped";
    private const string Embedded = "Embedded";
    private const string Unmapped = "Unmapped";
    private const string Missing = "Missing";
    private static readonly byte[] Synthetic = SyntheticFont.Bytes();

    [ManagedTest("PlayerDefaultFontTests.Run", Library = LibraryUse.Before, InFullRun = true, Order = 81)]
    public static void Run(string? native)
    {
        ArgumentNullException.ThrowIfNull(native);
        var scratch = Directory.CreateTempSubdirectory("disunity-default-font-");
        try
        {
            var mapped = WriteSynthetic(Path.Combine(scratch.FullName, "mapped.ttf"));
            var packed = Path.Combine(scratch.FullName, "packed.bin");
            File.WriteAllBytes(packed, [7, 9, 0, 1, 2, 3]);
            var notAface = WriteNotAFace(Path.Combine(scratch.FullName, "not-a-face.ttf"));
            RunDefault(native, scratch.FullName, packed);
            RunOverrides(native, scratch.FullName, packed, mapped);
            RunPrecedence(native, scratch.FullName, packed, mapped);
            RunCaseMismatch(native, scratch.FullName, packed, notAface);
            ProjectRouteKeepsItsOwnFonts(native, scratch.FullName, mapped);
        }
        finally
        {
            try { Unload(); }
            finally
            {
                // A player run registers its graphics device; later tests expect the null device.
                DisunityHost.SetGraphicsDevice(null);
                scratch.Delete(recursive: true);
            }
        }
        VerifyPackaging();
        Console.WriteLine("PASS: a built player's zero-length legacy fonts draw with the bridge's bundled Liberation Sans Regular");
    }

    /// <summary>No exact-name map: the boot scene, later scene, resource font and prefab font all hold
    /// the unmapped legacy name and draw with the bundled default. Any zero-length name also gets the
    /// default, while embedded nonempty bytes remain authoritative.</summary>
    private static void RunDefault(string native, string scratch, string packed)
    {
        Run(native, Request(scratch, packed, map: null));
        var drew = new List<bool>
        {
            Draw("boot scene", FindProbe("BootFont")!.Face, Legacy),
            Draw("later scene", AdditiveProbe("Later")!.Face, Legacy),
            Draw("resource font", Resources.Load<Font>("legacy")!, Legacy),
            Draw("prefab font", PrefabProbe()!.Face, Legacy),
        };
        Expect.That(drew.TrueForAll(face => face), "every built-player route drew the bundled default face");
        Expect.That(!Draw("embedded font", Resources.Load<Font>("embedded")!, Embedded),
            "the embedded nonempty range keeps its own bytes and stays undrawable");
        Expect.That(Draw("unmapped font", Resources.Load<Font>("unmapped")!, Unmapped),
            "an unmapped zero-length name also draws the bundled default");
        Expect.That(Draw("missing font", Resources.Load<Font>("missing")!, Missing),
            "every zero-length player font gets the bundled default regardless of its name");
        var identity = Resources.Load<Font>("legacy")!;
        Expect.That(ReferenceEquals(identity, Resources.Load<Font>("legacy")!),
            "the resource font keeps one object across loads");
        Expect.That(identity.dynamic, "the resource font retains the bundled face bytes for text layout");
    }

    /// <summary>An exact-name map of glyph-distinct synthetic bytes overrides the bundled default, and
    /// a map of a name the plan never embeds changes nothing it can be seen in.</summary>
    private static void RunOverrides(string native, string scratch, string packed, string mapped)
    {
        Run(native, Request(scratch, packed, new Dictionary<string, string> { [Legacy] = mapped }));
        AssertMapped("boot scene", FindProbe("BootFont")!.Face);
        AssertMapped("later scene", AdditiveProbe("Later")!.Face);
        AssertMapped("resource font", Resources.Load<Font>("legacy"));
        AssertMapped("prefab font", PrefabProbe()!.Face);
    }

    private static void AssertMapped(string source, Font? font)
    {
        Expect.That(Draw(source, font, Legacy), $"{source}: the override draws");
        Expect.Sequence(Synthetic, font!.FontData!,
            $"{source}: the exact-name override takes precedence over bundled bytes");
    }

    /// <summary>An embedded nonempty range wins even when its name is mapped, and a mapped name that
    /// the plan holds as an embedded range is never defaulted.</summary>
    private static void RunPrecedence(string native, string scratch, string packed, string mapped)
    {
        Run(native, Request(scratch, packed, new Dictionary<string, string>
        {
            [Legacy] = mapped, [Embedded] = mapped, [Unmapped] = mapped,
        }));
        Expect.That(!Draw("embedded font", Resources.Load<Font>("embedded")!, Embedded),
            "the embedded range wins over an exact-name map of its name and stays undrawable");
        Expect.That(Draw("boot scene", FindProbe("BootFont")!.Face, Legacy),
            "a mapped name with no embedded bytes draws the mapped face");
        Expect.That(Draw("missing font", Resources.Load<Font>("missing")!, Missing),
            "an unmapped zero-length name still draws the bundled default");
    }

    private static void RunCaseMismatch(string native, string scratch, string packed, string invalid)
    {
        Run(native, Request(scratch, packed, new Dictionary<string, string> { ["legacyruntime"] = invalid }));
        Expect.That(Draw("boot scene", FindProbe("BootFont")!.Face, Legacy),
            "the differently cased invalid override does not shadow the bundled face");
    }

    /// <summary>The project route resolves fonts from its own request map and never consults the
    /// bundled default.</summary>
    private static void ProjectRouteKeepsItsOwnFonts(string native, string scratch, string mapped)
    {
        var plan = Path.Combine(scratch, "project-plan.json");
        File.WriteAllText(plan, new JsonObject
        {
            ["scene"] = "level0", ["assets"] = new JsonArray(), ["sprites"] = new JsonArray(), ["textures"] = new JsonArray(),
            ["fonts"] = new JsonArray(), ["axes"] = new JsonArray(), ["differences"] = new JsonArray(),
            ["objects"] = new JsonArray
            {
                new JsonObject
                {
                    ["name"] = "ProjectFont", ["tag"] = "Untagged", ["layer"] = 0, ["active"] = true, ["parent"] = null, ["template"] = false,
                    ["position"] = new JsonArray(0, 0, 0), ["rotation"] = new JsonArray(0, 0, 0, 1), ["scale"] = new JsonArray(1, 1, 1), ["rect"] = null,
                    ["components"] = new JsonArray
                    {
                        new JsonObject
                        {
                            ["type"] = "Script", ["class"] = "PlayerDefaultFontProjectProbe",
                            ["enabled"] = true,
                            ["fields"] = new JsonObject { ["legacy"] = new JsonObject { ["$font"] = Legacy } },
                        },
                    },
                },
            },
        }.ToJsonString());
        var scripts = typeof(PlayerDefaultFontTests).Assembly.Location;
        var request = Path.Combine(scratch, "project-request.json");
        File.WriteAllText(request, JsonSerializer.Serialize(new Dictionary<string, object>
        {
            ["plan"] = plan, ["scripts"] = scripts, ["first_texture"] = 1,
            ["fonts"] = new Dictionary<string, string> { [Legacy] = mapped },
        }));
        Run(native, request);
        var projectFont = GameObject.Find("ProjectFont")!.GetComponent<PlayerDefaultFontProjectProbe>()!.legacy;
        Expect.That(Draw("project scene", projectFont, projectFont!.name),
            "the project route draws the font its request maps, unchanged");
        Expect.Sequence(Synthetic, projectFont!.FontData!, "the project uses its own mapped font bytes");
    }

    /// <summary>The bridge distributes the exact Liberation Sans Regular file under a stable resource
    /// name, with its full OFL 1.1 text, copyright and reserved font names, a concise provenance note
    /// beside them, and the face itself in one resource read once.</summary>
    private static void VerifyPackaging()
    {
        var bridge = typeof(PlayBridge).Assembly;
        const string prefix = "Disunity.Play.Assets.LiberationSans-";
        byte[] Read(string resource)
        {
            using var stream = bridge.GetManifestResourceStream(prefix + resource)
                ?? throw new InvalidOperationException($"missing packaged font resource {resource}");
            using var memory = new MemoryStream();
            stream.CopyTo(memory);
            return memory.ToArray();
        }
        Expect.That(Read("Regular.ttf").Length > 0, "the bridge packages the font bytes");
        var license = Encoding.UTF8.GetString(Read("OFL-1.1.txt"));
        foreach (var part in new[] { "SIL OPEN FONT LICENSE Version 1.1", "Google Corporation", "Red Hat",
                     "Liberation", "PERMISSION & CONDITIONS", "TERMINATION", "DISCLAIMER" })
            Expect.That(license.Contains(part, StringComparison.Ordinal), $"the packaged license carries {part}");
        var provenance = Encoding.UTF8.GetString(Read("provenance.txt"));
        foreach (var part in new[] { "2.1.5", "Liberation Sans", "fonts-liberation", "SIL OPEN FONT LICENSE Version 1.1" })
            Expect.That(provenance.Contains(part, StringComparison.Ordinal), $"the provenance note carries {part}");
    }

    /// <summary>Writes the request for one bridge run and calls <see cref="PlayBridge.Run"/>.</summary>
    private static string Request(string scratch, string packed, IReadOnlyDictionary<string, string>? map)
    {
        var data = Directory.CreateDirectory(Path.Combine(scratch, "Synthetic_Data")).FullName;
        Directory.CreateDirectory(Path.Combine(data, "Managed"));
        File.WriteAllText(Path.Combine(data, "ScriptingAssemblies.json"), """{"names":[],"types":[]}""");
        File.WriteAllText(Path.Combine(data, "RuntimeInitializeOnLoads.json"), """{"root":[]}""");
        var bootPlan = Path.Combine(scratch, "plan.json");
        var laterPlan = Path.Combine(scratch, "later.json");
        File.WriteAllText(bootPlan, ScenePlan("level0", "BootFont", template: false));
        File.WriteAllText(laterPlan, ScenePlan("level1", "LaterFont", template: false));
        File.WriteAllText(Path.Combine(scratch, "prefab.json"), ScenePlan("menu-prefab", "PrefabFont", template: true));
        var resources = Path.Combine(scratch, "resources.json");
        File.WriteAllText(resources, JsonSerializer.Serialize(new
        {
            entries = new[]
            {
                new { path = "legacy", @class = "Font", asset = 0 }, new { path = "embedded", @class = "Font", asset = 1 },
                new { path = "unmapped", @class = "Font", asset = 2 }, new { path = "missing", @class = "Font", asset = 3 },
                new { path = "menu-prefab", @class = "GameObject", asset = 4 },
            },
            assets = new object[]
            {
                FontAsset(Legacy, packed, 0), FontAsset(Embedded, packed, 3), FontAsset(Unmapped, packed, 0),
                FontAsset(Missing, packed, 0), new { type = "Prefab", name = "Menu prefab", plan = "prefab.json" },
            },
        }));
        var request = Path.Combine(scratch, "request.json");
        var fields = new Dictionary<string, object>
        {
            ["player"] = data, ["plan"] = bootPlan, ["resources"] = resources, ["first_texture"] = 1,
            ["scenes"] = new[] { new { name = "Boot", path = "Assets/Boot.unity", plan = bootPlan },
                new { name = "Later", path = "Assets/Later.unity", plan = laterPlan } },
            ["identity"] = new { company_name = "Synthetic", product_name = "Default font", version = "1", unity_version = "0", platform = "LinuxPlayer" },
            ["persistent"] = Path.Combine(scratch, "persistent"),
        };
        if (map is not null) fields["fonts"] = map;
        File.WriteAllText(request, JsonSerializer.Serialize(fields));
        return request;
    }

    private static object FontAsset(string name, string file, int length) =>
        new { type = "Font", name, file, offset = length, length };

    private static string ScenePlan(string scene, string holder, bool template) => new JsonObject
    {
        ["scene"] = scene, ["assets"] = new JsonArray(), ["sprites"] = new JsonArray(), ["textures"] = new JsonArray(),
        ["fonts"] = new JsonArray(), ["axes"] = new JsonArray(), ["differences"] = new JsonArray(),
        ["objects"] = new JsonArray
        {
            new JsonObject
            {
                ["name"] = holder, ["tag"] = "Untagged", ["layer"] = 0, ["active"] = true, ["parent"] = null, ["template"] = template,
                ["position"] = new JsonArray(0, 0, 0), ["rotation"] = new JsonArray(0, 0, 0, 1), ["scale"] = new JsonArray(1, 1, 1), ["rect"] = null,
                ["components"] = new JsonArray
                {
                    new JsonObject
                    {
                        ["type"] = "Script", ["class"] = "PlayerDefaultFontTests/Probe", ["assembly"] = typeof(PlayerDefaultFontTests).Assembly.GetName().Name,
                        ["enabled"] = true,
                        ["fields"] = new JsonObject
                        {
                            ["legacy"] = new JsonObject { ["$font"] = Legacy }, ["mapped"] = new JsonObject { ["$font"] = Mapped },
                        },
                    },
                },
            },
        },
    }.ToJsonString();

    /// <summary>Adds the named scene and returns its holder's probe, which the loader built with the
    /// fonts its plan named.</summary>
    private static Probe? AdditiveProbe(string scene)
    {
        var pending = SceneManager.LoadSceneAsync(scene, LoadSceneMode.Additive)!;
        DisunityHost.Step(0.01f);
        Expect.That(pending.isDone, $"the {scene} scene loaded");
        return GameObject.Find("LaterFont")?.GetComponent<Probe>();
    }

    private static Probe? FindProbe(string holder) => GameObject.Find(holder)?.GetComponent<Probe>();

    private static Probe? PrefabProbe()
    {
        var prefab = Resources.Load<GameObject>("menu-prefab")!;
        var clone = UnityEngine.Object.Instantiate(prefab);
        return clone.GetComponent<Probe>();
    }

    /// <summary>Draws two characters as UI text does and returns whether the font produced quads,
    /// asserting the font kept its planned name and either drew atlas-backed quads or none at all.</summary>
    private static bool Draw(string source, Font? font, string name)
    {
        Expect.That(font is not null && font.name == name, $"{source}: the font kept its planned name {name}");
        var text = new TextGenerator();
        var settings = new TextGenerationSettings
        {
            font = font!, color = Color.white, fontSize = 20, lineSpacing = 1, scaleFactor = 1,
            generationExtents = new Vector2(64, 64), pivot = new Vector2(0.5f, 0.5f),
        };
        var drew = text.PopulateWithErrors("AB", settings, null!);
        if (!drew)
        {
            Expect.Equal(0, text.vertexCount, $"{source}: a font that cannot draw produced no vertices");
            return false;
        }
        Expect.That(text.vertexCount == 8 && font!.material.mainTexture is not null,
            $"{source}: the font drew two atlas-backed quads");
        return true;
    }

    private static string WriteSynthetic(string path)
    {
        File.WriteAllBytes(path, Synthetic);
        return path;
    }

    private static string WriteNotAFace(string path)
    {
        File.WriteAllBytes(path, [1, 2, 3]);
        return path;
    }

    private static unsafe void Run(string native, string request)
    {
        Unload();
        Configure(native);
        if (Call(&PlayBridge.Run, request) != 0) throw new InvalidOperationException(BridgeError());
    }

    private static unsafe void Unload()
    {
        if (!DisunityHost.IsLoaded) return;
        delegate* unmanaged<int> unload = &PlayBridge.Unload;
        if (unload() != 0) throw new InvalidOperationException(BridgeError());
    }

    private static unsafe int Configure(string native)
    {
        var pointer = Marshal.StringToCoTaskMemUTF8(native);
        try
        {
            delegate* unmanaged<nint, int> configure = &PlayBridge.ConfigureNativeLibrary;
            return configure(pointer);
        }
        finally { Marshal.FreeCoTaskMem(pointer); }
    }

    private static unsafe int Call(delegate* unmanaged<nint, int> entry, string arg)
    {
        var pointer = Marshal.StringToCoTaskMemUTF8(arg);
        try { return entry(pointer); }
        finally { Marshal.FreeCoTaskMem(pointer); }
    }

    private static unsafe string BridgeError()
    {
        delegate* unmanaged<byte*, uint, uint*, int> error = &PlayBridge.Error;
        uint size;
        error(null, 0, &size);
        var bytes = new byte[size];
        fixed (byte* pointer = bytes) error(pointer, size, &size);
        return Encoding.UTF8.GetString(bytes);
    }

    /// <summary>Holds the fonts a plan's scripts name, as a player's UI script does.</summary>
    public sealed class Probe : MonoBehaviour
    {
        public Font? legacy = null;
        public Font? mapped = null;
        public Font? Face => legacy;
    }
}

internal sealed class PlayerDefaultFontProjectProbe : MonoBehaviour
{
    public Font? legacy = null;
}
